//! AI accounts: finding the CLIs, isolated homes, status checks and sign-in driven
//! in the background (the user never sees a terminal).

use super::env::provider_env;
use super::executables::{find_system, ExecutableSource, ResolvedExecutable};
use super::process::{run_capture, spawn_group};
use super::runtimes::RuntimeManager;
use super::Adapters;
use crate::orchestrator::{Commit, Orchestrator};
use crate::util::now_iso;
use anyhow::{anyhow, Result};
use beseem_core::decide::ReadModel;
use beseem_core::rpc::{LoginState, LoginStatus, ModelOption};
use beseem_core::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::ChildStdin;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// The sign-in page among the links a CLI prints: an https page on a real host beats a
/// local callback server (Codex first prints http://localhost:1455, then the OpenAI page).
fn better_login_url(current: Option<&str>, line: &str) -> Option<String> {
    let url_re = regex::Regex::new(r#"https?://[^\s"'<>]+"#).expect("valid regex");
    let score = |url: &str| match reqwest::Url::parse(url) {
        Ok(u) if u.scheme() == "https" && !matches!(u.host_str(), Some("localhost" | "127.0.0.1") | None) => 2,
        Ok(_) => 1,
        Err(_) => 0,
    };
    let best = url_re
        .find_iter(line)
        .map(|m| m.as_str().trim_end_matches(['.', ',', ';', ':', ')', ']', '>']).to_string())
        .max_by_key(|u| score(u))?;
    (score(&best) > current.map(score).unwrap_or(0)).then_some(best)
}

struct LoginHandle {
    state: Mutex<LoginState>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    cancel: CancellationToken,
}

pub struct AccountService {
    orch: Arc<Orchestrator>,
    data_dir: PathBuf,
    adapters: Adapters,
    runtimes: Arc<RuntimeManager>,
    fake: bool,
    /// One slot per provider: preparing Codex never blocks Claude.
    executables: HashMap<ProviderKind, tokio::sync::Mutex<Option<ResolvedExecutable>>>,
    logins: Mutex<HashMap<String, Arc<LoginHandle>>>,
    login_events: broadcast::Sender<LoginState>,
    /// Models of each account's subscription, asked to its CLI at most once an hour.
    models: Mutex<HashMap<String, (std::time::Instant, Vec<ModelOption>)>>,
}

impl AccountService {
    pub fn new(orch: Arc<Orchestrator>, data_dir: PathBuf, adapters: Adapters, runtimes: Arc<RuntimeManager>, fake: bool) -> Self {
        Self {
            orch,
            data_dir,
            adapters,
            runtimes,
            fake,
            executables: ProviderKind::ALL.into_iter().map(|p| (p, tokio::sync::Mutex::new(None))).collect(),
            logins: Default::default(),
            login_events: broadcast::channel(64).0,
            models: Mutex::new(HashMap::new()),
        }
    }

    pub fn subscribe_logins(&self) -> broadcast::Receiver<LoginState> {
        self.login_events.subscribe()
    }

    /// The CLI to run: the one on the PC if recent enough, else the one Beseem
    /// downloaded, else download it now.
    pub async fn executable(&self, provider: ProviderKind) -> Result<ResolvedExecutable> {
        if self.fake {
            return Ok(ResolvedExecutable { path: "fake".into(), version: "demo".into(), source: ExecutableSource::Managed, path_dirs: vec![] });
        }
        let mut slot = self.executables[&provider].lock().await;
        if let Some(exe) = slot.as_ref().filter(|e| e.path.exists()) {
            return Ok(exe.clone());
        }
        let resolved = match find_system(provider, &self.runtimes.spec(provider).min_cli_version).await {
            Some(system) => system,
            None => match self.runtimes.active(provider) {
                Some(active) => active.executable(),
                None => self.runtimes.ensure(provider).await?.executable(),
            },
        };
        *slot = Some(resolved.clone());
        Ok(resolved)
    }

    /// Forget resolved CLIs (after an update).
    pub async fn invalidate_executables(&self) {
        for slot in self.executables.values() {
            *slot.lock().await = None;
        }
    }

    pub fn env(&self, account: &Account) -> HashMap<String, String> {
        provider_env(account, std::env::vars())
    }

    pub fn list(&self) -> Vec<Account> {
        self.orch.read(|s| s.accounts())
    }

    pub fn get(&self, id: &str) -> Result<Account> {
        self.orch.read(|s| s.account(id)).ok_or_else(|| anyhow!("Account not found."))
    }

    /// The models of an account's subscription (cached for an hour).
    pub async fn models(&self, id: &str) -> Result<Vec<ModelOption>> {
        let account = self.get(id)?;
        let adapter = self.adapters.get(&account.provider).ok_or_else(|| anyhow!("Provider unavailable."))?.clone();
        if self.fake {
            return Ok(adapter.models(&account));
        }
        if let Some((at, list)) = self.models.lock().unwrap_or_else(|p| p.into_inner()).get(id) {
            if at.elapsed() < Duration::from_secs(3600) {
                return Ok(list.clone());
            }
        }
        let exe = self.executable(account.provider).await?;
        let list = adapter.list_models(&account, &exe, &self.env(&account)).await;
        if list.len() > 1 {
            self.models.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_string(), (std::time::Instant::now(), list.clone()));
        }
        Ok(list)
    }

    /// The fast, economical model of an account's subscription ("" = its default).
    pub async fn fast_model(&self, account: &Account) -> String {
        let list = self.models(&account.id).await.unwrap_or_default();
        let fast = super::pick_fast(&list);
        if !fast.is_empty() {
            return fast;
        }
        self.adapters.get(&account.provider).map(|a| a.fast_model(account)).unwrap_or_default()
    }

    /// The balanced model of an account's subscription (Sonnet, Sol…; "" = its default).
    pub async fn balanced_model(&self, account: &Account) -> String {
        let list = self.models(&account.id).await.unwrap_or_default();
        let balanced = super::pick_balanced(&list);
        if !balanced.is_empty() {
            return balanced;
        }
        self.adapters.get(&account.provider).map(|a| a.balanced_model(account)).unwrap_or_default()
    }

    fn save(&self, account: Account) -> Result<Account> {
        let saved = account.clone();
        self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::AccountUpserted { account }]))))?;
        Ok(saved)
    }

    /// One-button setup: adopts the logins already on this PC as "system" accounts.
    pub async fn detect(&self) -> Result<Vec<Account>> {
        for provider in ProviderKind::ALL {
            let existing = self.list().into_iter().find(|a| a.provider == provider && a.kind == AccountKind::System);
            if let Some(existing) = existing {
                self.refresh(&existing.id).await?;
                continue;
            }
            let now = now_iso();
            let candidate = Account {
                id: format!("system-{}", provider.as_str()),
                provider,
                kind: AccountKind::System,
                label: format!("{} (ce PC)", provider.display_name()),
                home_path: None,
                status: AccountStatus::Checking,
                status_detail: None,
                email: None,
                plan: None,
                cli_version: None,
                created_at: now.clone(),
                updated_at: now,
            };
            let checked = self.check(candidate).await;
            // Only a PC login that works is adopted; otherwise the user adds an account.
            if checked.status == AccountStatus::Ready {
                self.save(checked)?;
            }
        }
        Ok(self.list())
    }

    /// Adds an isolated account with its own home in the data folder.
    pub async fn add(&self, id: &str, provider: ProviderKind, label: &str) -> Result<Account> {
        if self.orch.read(|s| s.account(id)).is_some() {
            return self.refresh(id).await;
        }
        let home = self.data_dir.join("profiles").join(provider.as_str()).join(id);
        std::fs::create_dir_all(&home)?;
        let now = now_iso();
        let label = label.trim();
        let account = Account {
            id: id.into(),
            provider,
            kind: AccountKind::Managed,
            label: if label.is_empty() { provider.display_name().into() } else { label.into() },
            home_path: Some(home.to_string_lossy().into_owned()),
            status: AccountStatus::Checking,
            status_detail: None,
            email: None,
            plan: None,
            cli_version: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.save(account.clone())?;
        let checked = self.check(account).await;
        self.save(checked)
    }

    pub async fn refresh(&self, id: &str) -> Result<Account> {
        let account = self.get(id)?;
        // A new sign-in can change the subscription, hence the models.
        self.models.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        let checked = self.check(account).await;
        self.save(checked)
    }

    /// Removes the account and its attribution from every workspace.
    pub fn remove(&self, id: &str) -> Result<bool> {
        self.orch.write(|store| {
            if store.account(id).is_none() {
                return Ok((None, false));
            }
            let now = now_iso();
            let mut events = vec![DomainEvent::AccountRemoved { account_id: id.into() }];
            for mut ws in store.workspaces().into_iter().filter(|w| w.account_ids.iter().any(|a| a == id)) {
                ws.account_ids.retain(|a| a != id);
                if ws.default_model.as_ref().is_some_and(|m| m.account_id == id) {
                    ws.default_model = ws.account_ids.first().map(|a| ModelSelection { account_id: a.clone(), model: String::new() });
                }
                ws.updated_at = now.clone();
                events.push(DomainEvent::WorkspaceUpserted { workspace: ws });
            }
            Ok((Some(Commit::events(events)), true))
        })
    }

    /// Reads the account's login state from its CLI, without starting any login.
    async fn check(&self, account: Account) -> Account {
        let now = now_iso();
        if self.fake {
            return Account { status: AccountStatus::Ready, status_detail: Some(Message::new("account.demo_mode")), cli_version: Some("demo".into()), updated_at: now, ..account };
        }
        let exe = match self.executable(account.provider).await {
            Ok(exe) => exe,
            Err(error) => {
                return Account {
                    status: AccountStatus::MissingCli,
                    status_detail: Some(
                        Message::new("account.cli_setup_failed").with("provider", account.provider.display_name()).with("detail", format!("{error:#}")),
                    ),
                    updated_at: now,
                    ..account
                }
            }
        };
        if let Some(home) = &account.home_path {
            let _ = std::fs::create_dir_all(home);
        }
        let env = self.env(&account);
        let base = Account { cli_version: Some(exe.version.clone()), updated_at: now, ..account };
        let timeout = Duration::from_secs(20);
        match base.provider {
            ProviderKind::Claude => {
                let Some(out) = run_capture(&exe.path, &["auth", "status", "--json"], &env, timeout).await else {
                    return Account { status: AccountStatus::Error, status_detail: Some(Message::new("account.cli_not_responding").with("provider", "Claude Code")), ..base };
                };
                match serde_json::from_str::<serde_json::Value>(&out.stdout) {
                    Ok(status) if status["loggedIn"].as_bool() == Some(true) => Account {
                        status: AccountStatus::Ready,
                        status_detail: None,
                        email: status["email"].as_str().map(str::to_string),
                        plan: status["subscriptionType"].as_str().map(str::to_string),
                        ..base
                    },
                    Ok(_) => Account { status: AccountStatus::NeedsLogin, status_detail: None, email: None, plan: None, ..base },
                    Err(_) => Account {
                        status: AccountStatus::Error,
                        status_detail: Some(Message::raw(format!("{}{}", out.stderr, out.stdout).chars().take(300).collect::<String>())),
                        ..base
                    },
                }
            }
            ProviderKind::Codex => {
                let Some(out) = run_capture(&exe.path, &["login", "status"], &env, timeout).await else {
                    return Account { status: AccountStatus::Error, status_detail: Some(Message::new("account.cli_not_responding").with("provider", "Codex")), ..base };
                };
                let text = format!("{}\n{}", out.stdout, out.stderr).to_lowercase();
                if text.contains("not logged in") {
                    Account { status: AccountStatus::NeedsLogin, status_detail: None, ..base }
                } else if out.success && text.contains("logged in") {
                    let plan = if text.contains("chatgpt") { Some("chatgpt".into()) } else if text.contains("api key") { Some("api_key".into()) } else { None };
                    Account { status: AccountStatus::Ready, status_detail: None, plan, ..base }
                } else {
                    Account { status: AccountStatus::Error, status_detail: Some(Message::raw(text.trim().chars().take(300).collect::<String>())), ..base }
                }
            }
        }
    }

    // ---- sign-in --------------------------------------------------------------

    fn publish(&self, handle: &LoginHandle) -> LoginState {
        let mut state = handle.state.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let len = state.output.len();
        state.output = state.output.split_off(len.saturating_sub(40));
        let _ = self.login_events.send(state.clone());
        state
    }

    fn login(&self, id: &str) -> Result<Arc<LoginHandle>> {
        self.logins.lock().unwrap_or_else(|p| p.into_inner()).get(id).cloned().ok_or_else(|| anyhow!("Sign-in not found."))
    }

    /// Starts the provider's own sign-in in the background. The CLI opens the browser;
    /// its URL is also given to the UI, and a code can be typed if the CLI asks for one.
    pub async fn start_login(self: &Arc<Self>, account_id: &str) -> Result<LoginState> {
        let account = self.get(account_id)?;
        let running = self
            .logins
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .find(|h| {
                let s = h.state.lock().unwrap_or_else(|p| p.into_inner());
                s.account_id == account_id && s.status == LoginStatus::Running
            })
            .cloned();
        if let Some(handle) = running {
            return Ok(self.publish(&handle));
        }
        let exe = self.executable(account.provider).await?;
        if let Some(home) = &account.home_path {
            std::fs::create_dir_all(home)?;
        }
        let args: Vec<String> = match account.provider {
            ProviderKind::Claude => vec!["auth".into(), "login".into(), "--claudeai".into()],
            ProviderKind::Codex => vec!["login".into()],
        };
        let mut child = spawn_group(&exe.path, &args, &self.env(&account), None)?;
        let handle = Arc::new(LoginHandle {
            state: Mutex::new(LoginState {
                login_id: uuid::Uuid::new_v4().to_string(),
                account_id: account_id.into(),
                status: LoginStatus::Running,
                url: None,
                awaiting_code: false,
                output: Vec::new(),
                message: None,
            }),
            stdin: tokio::sync::Mutex::new(child.inner().stdin.take()),
            cancel: CancellationToken::new(),
        });
        let login_id = handle.state.lock().unwrap_or_else(|p| p.into_inner()).login_id.clone();
        self.logins.lock().unwrap_or_else(|p| p.into_inner()).insert(login_id.clone(), handle.clone());

        let code_re = regex::Regex::new(r"(?i)(paste|enter|coller|saisir).{0,40}code|code.{0,20}(here|ici)").expect("valid regex");
        // Colors (CSI) and terminal hyperlinks (OSC 8) are removed before reading a line.
        let ansi_re = regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)").expect("valid regex");
        for reader in [child.inner().stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>), child.inner().stderr.take().map(|s| Box::new(s) as _)]
            .into_iter()
            .flatten()
        {
            let (service, handle, code_re, ansi_re) = (self.clone(), handle.clone(), code_re.clone(), ansi_re.clone());
            tokio::spawn(async move {
                // Reads raw chunks: a prompt without a trailing newline ("Paste code here
                // if prompted > ") must still be seen, so the pending text is checked too.
                let mut reader = reader;
                let mut chunk = [0u8; 4096];
                let mut pending: Vec<u8> = Vec::new();
                loop {
                    let n = match reader.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    pending.extend_from_slice(&chunk[..n]);
                    let mut lines = Vec::new();
                    while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                        let raw: Vec<u8> = pending.drain(..=end).collect();
                        lines.push(ansi_re.replace_all(&String::from_utf8_lossy(&raw), "").trim().to_string());
                    }
                    let partial = ansi_re.replace_all(&String::from_utf8_lossy(&pending), "").trim().to_string();
                    {
                        let mut state = handle.state.lock().unwrap_or_else(|p| p.into_inner());
                        for line in lines.iter().filter(|l| !l.is_empty()) {
                            state.output.push(line.clone());
                            if let Some(url) = better_login_url(state.url.as_deref(), line) {
                                state.url = Some(url);
                            }
                            if code_re.is_match(line) {
                                state.awaiting_code = true;
                            }
                        }
                        if code_re.is_match(&partial) {
                            state.awaiting_code = true;
                        }
                    }
                    service.publish(&handle);
                }
            });
        }

        let (service, waiter) = (self.clone(), handle.clone());
        let account_id = account_id.to_string();
        tokio::spawn(async move {
            let exit = tokio::select! {
                status = child.wait() => status.ok(),
                _ = waiter.cancel.cancelled() => { let _ = child.kill().await; None }
            };
            let still_running = waiter.state.lock().unwrap_or_else(|p| p.into_inner()).status == LoginStatus::Running;
            if still_running {
                let refreshed = service.refresh(&account_id).await.ok();
                let ok = exit.is_some_and(|s| s.success()) && refreshed.is_some_and(|a| a.status == AccountStatus::Ready);
                let mut state = waiter.state.lock().unwrap_or_else(|p| p.into_inner());
                state.status = if ok { LoginStatus::Succeeded } else { LoginStatus::Failed };
                state.awaiting_code = false;
                state.message = Some(Message::new(if ok { "login.succeeded" } else { "login.failed" }));
            }
            service.publish(&waiter);
            tokio::time::sleep(Duration::from_secs(60)).await;
            service.logins.lock().unwrap_or_else(|p| p.into_inner()).remove(&login_id);
        });
        Ok(self.publish(&handle))
    }

    pub async fn login_input(&self, login_id: &str, text: &str) -> Result<LoginState> {
        let handle = self.login(login_id)?;
        if handle.state.lock().unwrap_or_else(|p| p.into_inner()).status == LoginStatus::Running {
            if let Some(stdin) = handle.stdin.lock().await.as_mut() {
                stdin.write_all(format!("{}\n", text.trim()).as_bytes()).await?;
                stdin.flush().await?;
            }
            handle.state.lock().unwrap_or_else(|p| p.into_inner()).awaiting_code = false;
        }
        Ok(self.publish(&handle))
    }

    pub fn cancel_login(&self, login_id: &str) -> Result<LoginState> {
        let handle = self.login(login_id)?;
        {
            let mut state = handle.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.status == LoginStatus::Running {
                state.status = LoginStatus::Cancelled;
                state.message = Some(Message::new("login.cancelled"));
                handle.cancel.cancel();
            }
        }
        Ok(self.publish(&handle))
    }

    pub fn dispose(&self) {
        for handle in self.logins.lock().unwrap_or_else(|p| p.into_inner()).values() {
            handle.cancel.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::better_login_url;

    #[test]
    fn the_sign_in_page_wins_over_a_local_callback_server() {
        let mut url = None;
        for line in [
            "Starting local login server on http://localhost:1455.",
            "If your browser did not open, navigate to this URL to authenticate:",
            "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_x&state=abc",
            "Also see https://example.com/help.",
        ] {
            if let Some(better) = better_login_url(url.as_deref(), line) {
                url = Some(better);
            }
        }
        assert_eq!(url.as_deref(), Some("https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_x&state=abc"));
        assert_eq!(
            better_login_url(None, "Visit https://claude.ai/oauth/authorize?code=true."),
            Some("https://claude.ai/oauth/authorize?code=true".into())
        );
    }
}
