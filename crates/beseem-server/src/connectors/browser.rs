//! An invisible browser for website connectors: the PC's own Edge or Chrome, started
//! headless with a fresh profile for each run and driven over the DevTools protocol.
//! Every request of the page goes through Beseem first: only the connector's sites are
//! reached, and reading actions cannot send forms.

use anyhow::{anyhow, bail, Context, Result};
use beseem_core::domain_matches;
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as WsMessage;

const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const PROFILE_PREFIX: &str = "beseem-browser-";

/// The DevTools address a running browser wrote in its profile.
fn devtools_endpoint(profile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
    let mut lines = text.lines();
    let (port, path) = (lines.next()?.trim(), lines.next()?.trim());
    (!port.is_empty() && path.starts_with('/')).then(|| format!("ws://127.0.0.1:{port}{path}"))
}

/// Closes the browsers a crash of Beseem left running (their profiles are still in
/// `dir`), then removes the profiles. Returns how many browsers it closed.
pub async fn sweep_orphans(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let profiles: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(PROFILE_PREFIX) && e.path().is_dir())
        .map(|e| e.path())
        .collect();
    let mut closed = 0;
    for profile in profiles {
        if let Some(endpoint) = devtools_endpoint(&profile) {
            if close_at(&endpoint).await {
                closed += 1;
            }
        }
        // The browser releases its files once it has quit.
        for _ in 0..50 {
            if std::fs::remove_dir_all(&profile).is_ok() || !profile.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    closed
}

/// Asks the browser listening there to quit (nothing happens if none is).
async fn close_at(endpoint: &str) -> bool {
    let connect = tokio::time::timeout(Duration::from_secs(2), tokio_tungstenite::connect_async(endpoint)).await;
    let Ok(Ok((mut socket, _))) = connect else { return false };
    let request = json!({ "id": 1, "method": "Browser.close" }).to_string();
    if socket.send(WsMessage::Text(request.into())).await.is_err() {
        return false;
    }
    // The answer, or the connection closing as the browser quits.
    let _ = tokio::time::timeout(Duration::from_secs(3), socket.next()).await;
    true
}

/// Where Edge or Chrome is installed (BESEEM_BROWSER overrides).
pub fn find_browser() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("BESEEM_BROWSER").map(PathBuf::from).filter(|p| p.exists()) {
        return Some(path);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for base in ["ProgramFiles(x86)", "ProgramFiles", "LocalAppData"].iter().filter_map(std::env::var_os) {
            let base = PathBuf::from(base);
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
        }
    } else if cfg!(target_os = "macos") {
        candidates.push("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge".into());
        candidates.push("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into());
        candidates.push("/Applications/Chromium.app/Contents/MacOS/Chromium".into());
    } else {
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            for name in ["microsoft-edge", "google-chrome", "google-chrome-stable", "chromium", "chromium-browser"] {
                candidates.push(dir.join(name));
            }
        }
    }
    candidates.into_iter().find(|p| p.exists())
}

/// What the page may reach, and what it is doing now.
#[derive(Debug, Clone)]
pub struct NetworkPolicy {
    /// Sites the page may reach (each with its subdomains).
    pub hosts: Vec<String>,
    /// Only GET, HEAD and OPTIONS requests (reading actions): no form can be sent.
    pub read_only: bool,
}

impl NetworkPolicy {
    /// Why a request is refused, if it is.
    pub fn refusal(&self, url: &str, method: &str) -> Option<String> {
        let Ok(parsed) = reqwest::Url::parse(url) else { return Some(format!("invalid address {url}")) };
        match parsed.scheme() {
            "http" | "https" | "ws" | "wss" => {}
            "data" | "blob" | "about" => return None,
            other => return Some(format!("{other}: addresses are not allowed")),
        }
        let host = parsed.host_str().unwrap_or_default();
        if !self.hosts.iter().any(|h| domain_matches(h, host)) {
            return Some(format!("{host} is not one of the connector's sites"));
        }
        if self.read_only && !matches!(method, "GET" | "HEAD" | "OPTIONS") {
            return Some(format!("{method} {host}: a reading action cannot send data"));
        }
        None
    }
}

struct Shared {
    out: mpsc::UnboundedSender<String>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>,
    /// Pages fully loaded so far (Page.loadEventFired).
    loads: AtomicU64,
    policy: Mutex<NetworkPolicy>,
    blocked: Mutex<Vec<String>>,
}

impl Shared {
    fn send(&self, session: Option<&str>, method: &str, params: Value) -> (u64, oneshot::Receiver<Result<Value>>) {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).insert(id, tx);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let _ = self.out.send(message.to_string());
        (id, rx)
    }

    /// Every request of the page waits here until Beseem lets it through or refuses it.
    fn on_request_paused(&self, session: Option<&str>, params: &Value) {
        let request_id = params["requestId"].clone();
        let url = params.pointer("/request/url").and_then(Value::as_str).unwrap_or_default();
        let method = params.pointer("/request/method").and_then(Value::as_str).unwrap_or("GET");
        let refusal = self.policy.lock().unwrap_or_else(|p| p.into_inner()).refusal(url, method);
        match refusal {
            None => drop(self.send(session, "Fetch.continueRequest", json!({ "requestId": request_id }))),
            Some(reason) => {
                let mut blocked = self.blocked.lock().unwrap_or_else(|p| p.into_inner());
                if blocked.len() < 50 && !blocked.contains(&reason) {
                    blocked.push(reason);
                }
                drop(self.send(session, "Fetch.failRequest", json!({ "requestId": request_id, "errorReason": "BlockedByClient" })));
            }
        }
    }
}

/// A running invisible browser with one page.
pub struct Browser {
    shared: Arc<Shared>,
    session: String,
    _child: tokio::process::Child,
    _profile: tempfile::TempDir,
    reader: tokio::task::JoinHandle<()>,
    _writer: tokio::task::JoinHandle<()>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // The browser may run apart from the process Beseem started: ask it to quit. The
        // writer sends it, then stops once every handle on the channel is gone.
        drop(self.shared.send(None, "Browser.close", json!({})));
        self.reader.abort();
    }
}

impl Browser {
    /// Starts a browser with a fresh profile in `profiles` (kept there so that a browser
    /// left running by a crash can be found and closed), or in the system's temp folder.
    pub async fn launch(policy: NetworkPolicy, profiles: Option<&Path>) -> Result<Browser> {
        let path = find_browser().ok_or_else(|| anyhow!("no_browser"))?;
        let builder = {
            let mut builder = tempfile::Builder::new();
            builder.prefix(PROFILE_PREFIX);
            builder
        };
        let profile = match profiles {
            Some(dir) => {
                std::fs::create_dir_all(dir)?;
                builder.tempdir_in(dir)?
            }
            None => builder.tempdir()?,
        };
        let args: Vec<String> = [
            "--headless=new",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-sync",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-default-apps",
            "--mute-audio",
            "--window-size=1280,900",
        ]
        .iter()
        .map(|s| s.to_string())
        .chain([format!("--user-data-dir={}", profile.path().display()), "about:blank".into()])
        .collect();
        let mut command = tokio::process::Command::new(&path);
        command.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // no console window
        let child = command.spawn().context("starting the browser")?;
        // The browser writes its DevTools address in the profile once it listens (the
        // launcher may hand over to another process and exit, so its output is not used).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let endpoint = loop {
            if let Some(endpoint) = devtools_endpoint(profile.path()) {
                break endpoint;
            }
            if tokio::time::Instant::now() > deadline {
                bail!("the browser did not start");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };

        let (socket, _) = tokio_tungstenite::connect_async(endpoint.as_str()).await.context("connecting to the browser")?;
        let (mut sink, mut stream) = socket.split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        let shared = Arc::new(Shared {
            out,
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            loads: AtomicU64::new(0),
            policy: Mutex::new(policy),
            blocked: Mutex::new(Vec::new()),
        });
        let writer = tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                if sink.send(WsMessage::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });
        let reader_shared = shared.clone();
        let reader = tokio::spawn(async move {
            while let Some(Ok(message)) = stream.next().await {
                let WsMessage::Text(text) = message else { continue };
                let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                if let Some(id) = value.get("id").and_then(Value::as_u64) {
                    let entry = reader_shared.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
                    if let Some(tx) = entry {
                        let result = match value.get("error") {
                            Some(error) => Err(anyhow!("{}", error["message"].as_str().unwrap_or("browser error"))),
                            None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = tx.send(result);
                    }
                    continue;
                }
                let session = value.get("sessionId").and_then(Value::as_str);
                match value.get("method").and_then(Value::as_str) {
                    Some("Fetch.requestPaused") => reader_shared.on_request_paused(session, &value["params"]),
                    Some("Page.loadEventFired") => {
                        reader_shared.loads.fetch_add(1, Ordering::SeqCst);
                    }
                    _ => {}
                }
            }
            // The browser is gone: fail whatever still waits.
            for (_, tx) in reader_shared.pending.lock().unwrap_or_else(|p| p.into_inner()).drain() {
                let _ = tx.send(Err(anyhow!("the browser closed")));
            }
        });

        let mut browser = Browser { shared, session: String::new(), _child: child, _profile: profile, reader, _writer: writer };
        let target = browser.call_browser("Target.createTarget", json!({ "url": "about:blank" })).await?;
        let target_id = target["targetId"].as_str().ok_or_else(|| anyhow!("no page"))?.to_string();
        let attached = browser.call_browser("Target.attachToTarget", json!({ "targetId": target_id, "flatten": true })).await?;
        browser.session = attached["sessionId"].as_str().ok_or_else(|| anyhow!("no page session"))?.to_string();
        browser.call("Page.enable", json!({})).await?;
        browser.call("Fetch.enable", json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] })).await?;
        let _ = browser.call_browser("Browser.setDownloadBehavior", json!({ "behavior": "deny" })).await;
        Ok(browser)
    }

    async fn wait(rx: oneshot::Receiver<Result<Value>>, method: &str) -> Result<Value> {
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => bail!("the browser closed"),
            Err(_) => bail!("the browser did not answer ({method})"),
        }
    }

    async fn call_browser(&self, method: &str, params: Value) -> Result<Value> {
        let (_, rx) = self.shared.send(None, method, params);
        Self::wait(rx, method).await
    }

    /// A DevTools command on the page.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let (_, rx) = self.shared.send(Some(&self.session), method, params);
        Self::wait(rx, method).await
    }

    /// Quits the browser (it may run apart from the process Beseem started).
    pub async fn close(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(3), self.call_browser("Browser.close", json!({}))).await;
    }

    pub fn set_read_only(&self, read_only: bool) {
        self.shared.policy.lock().unwrap_or_else(|p| p.into_inner()).read_only = read_only;
    }

    /// Requests refused so far (for the run's report).
    pub fn blocked(&self) -> Vec<String> {
        self.shared.blocked.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn loads(&self) -> u64 {
        self.shared.loads.load(Ordering::SeqCst)
    }

    /// Evaluates an expression in the page; returns its value (JSON).
    pub async fn eval(&self, expression: &str) -> Result<Value> {
        let result = self.call("Runtime.evaluate", json!({ "expression": expression, "awaitPromise": true, "returnByValue": true })).await?;
        if let Some(exception) = result.get("exceptionDetails") {
            let text = exception.pointer("/exception/description").and_then(Value::as_str).or_else(|| exception["text"].as_str()).unwrap_or("error in the page");
            bail!("{}", text.lines().next().unwrap_or(text));
        }
        Ok(result.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    /// Opens an address and waits until the page is loaded.
    pub async fn goto(&self, url: &str) -> Result<()> {
        let before = self.loads();
        let result = self.call("Page.navigate", json!({ "url": url })).await?;
        if let Some(error) = result.get("errorText").and_then(Value::as_str) {
            let blocked = self.blocked();
            bail!("cannot open {url}: {error}{}", if blocked.is_empty() { String::new() } else { format!(" ({})", blocked.join("; ")) });
        }
        self.wait_load_after(before, Duration::from_secs(30)).await
    }

    /// Waits for a page load after `before` loads were counted.
    pub async fn wait_load_after(&self, before: u64, timeout: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        while self.loads() <= before {
            if tokio::time::Instant::now() > deadline {
                bail!("the page did not finish loading");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    /// The page's cookies for the connector's sites (to keep the session).
    pub async fn cookies(&self, hosts: &[String]) -> Result<Vec<Value>> {
        let result = self.call_browser("Storage.getCookies", json!({})).await?;
        let keep = |c: &Value| {
            let domain = c["domain"].as_str().unwrap_or_default().trim_start_matches('.');
            hosts.iter().any(|h| domain_matches(h, domain))
        };
        Ok(result["cookies"].as_array().cloned().unwrap_or_default().into_iter().filter(keep).collect())
    }

    /// Restores cookies kept from an earlier run.
    pub async fn set_cookies(&self, cookies: &[Value]) -> Result<()> {
        let params: Vec<Value> = cookies
            .iter()
            .map(|c| {
                let mut p = json!({
                    "name": c["name"], "value": c["value"], "domain": c["domain"], "path": c["path"],
                    "secure": c["secure"], "httpOnly": c["httpOnly"],
                });
                if let Some(same_site) = c.get("sameSite").filter(|v| v.is_string()) {
                    p["sameSite"] = same_site.clone();
                }
                if c["session"] != true {
                    if let Some(expires) = c.get("expires").and_then(Value::as_f64).filter(|e| *e > 0.0) {
                        p["expires"] = json!(expires);
                    }
                }
                p
            })
            .collect();
        if !params.is_empty() {
            self.call_browser("Storage.setCookies", json!({ "cookies": params })).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_only_reaches_the_connector_sites() {
        let mut policy = NetworkPolicy { hosts: vec!["portail.exemple.fr".into(), "cdn.exemple.fr".into()], read_only: true };
        assert_eq!(policy.refusal("https://portail.exemple.fr/factures", "GET"), None);
        assert_eq!(policy.refusal("https://img.cdn.exemple.fr/logo.png", "GET"), None);
        assert!(policy.refusal("https://evil.com/?c=secret", "GET").is_some());
        assert!(policy.refusal("https://portail.exemple.fr.evil.com/", "GET").is_some());
        assert!(policy.refusal("https://portail.exemple.fr/payer", "POST").is_some(), "reading actions send nothing");
        assert!(policy.refusal("file:///C:/secret.txt", "GET").is_some());
        assert_eq!(policy.refusal("data:image/png;base64,AAAA", "GET"), None);
        policy.read_only = false;
        assert_eq!(policy.refusal("https://portail.exemple.fr/payer", "POST"), None);
    }
}
