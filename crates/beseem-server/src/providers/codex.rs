//! Codex, driven directly through its app server (`codex app-server`, JSON-RPC over
//! stdio, the protocol of Codex's own IDE extension), logged in with the user's own
//! account. One app server per turn: start or resume the view's thread, start the turn,
//! stream its items. Messages sent meanwhile join the running turn (`turn/steer`). The
//! sandbox is read-only, approvals are off, and Beseem's tools are reached over the MCP
//! endpoint, pre-approved since they only touch the turn's view.

use super::process::spawn_group;
use super::{friendly_error, ProviderAdapter, ProviderEvent, Steer, TurnInput};
use crate::tools::MCP_SERVER_NAME;
use beseem_core::rpc::ModelOption;
use beseem_core::{Account, Message, ProviderKind, ToolCallStatus};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

pub struct CodexAdapter;

/// Env var carrying the MCP bearer token, so it never appears on the command line.
const TOKEN_ENV: &str = "BESEEM_MCP_TOKEN";

fn toml_string(value: &str) -> String {
    serde_json::to_string(value).expect("strings serialize")
}

/// Models come from the account's own Codex cache, never hard-coded.
fn cached_models(account: &Account) -> Vec<ModelOption> {
    let home = account
        .home_path
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
        .or_else(|| dirs_home().map(|h| h.join(".codex")));
    let Some(home) = home else { return Vec::new() };
    let Ok(raw) = std::fs::read_to_string(home.join("models_cache.json")) else { return Vec::new() };
    let Ok(cache) = serde_json::from_str::<Value>(&raw) else { return Vec::new() };
    cache["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m.get("visibility").and_then(Value::as_str).unwrap_or("list") == "list")
        .filter_map(|m| {
            let slug = m.get("slug")?.as_str()?.to_string();
            Some(ModelOption {
                label: Message::raw(m.get("display_name").and_then(Value::as_str).unwrap_or(&slug)),
                // OpenAI's own description, in English.
                hint: m.get("description").and_then(Value::as_str).filter(|d| !d.is_empty()).map(Message::raw),
                id: slug,
            })
        })
        .collect()
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Command line of the app server: Beseem's MCP server and the settings of every turn.
pub fn app_server_args(input: &TurnInput) -> Vec<String> {
    args_for(&input.mcp_url, &user_mcp_servers(&input.env))
}

/// MCP servers the user added to the account's own Codex config (`config.toml` in its
/// CODEX_HOME), Beseem's excepted.
fn user_mcp_servers(env: &HashMap<String, String>) -> Vec<String> {
    let home = env
        .get("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| env.get(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| PathBuf::from(h).join(".codex")))
        .or_else(|| dirs_home().map(|h| h.join(".codex")));
    let Some(raw) = home.and_then(|h| std::fs::read_to_string(h.join("config.toml")).ok()) else { return Vec::new() };
    servers_in(&raw)
}

fn servers_in(config: &str) -> Vec<String> {
    let Ok(config) = config.parse::<toml::Table>() else {
        tracing::warn!("could not read the Codex config.toml: its MCP servers stay as they are");
        return Vec::new();
    };
    let Some(servers) = config.get("mcp_servers").and_then(toml::Value::as_table) else { return Vec::new() };
    servers
        .keys()
        .filter(|name| name.as_str() != MCP_SERVER_NAME)
        // Codex only accepts these characters in a server name; anything else could not be
        // named in a `--config` key anyway.
        .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .cloned()
        .collect()
}

fn args_for(mcp_url: &str, user_servers: &[String]) -> Vec<String> {
    let server = format!("mcp_servers.{MCP_SERVER_NAME}");
    let mut args: Vec<String> = vec!["app-server".into()];
    let mut config = |key: String, value: String| {
        args.push("--config".into());
        args.push(format!("{key}={value}"));
    };
    config(format!("{server}.url"), toml_string(mcp_url));
    config(format!("{server}.bearer_token_env_var"), toml_string(TOKEN_ENV));
    // Long enough for a connector call that waits for the user's confirmation, then runs.
    config(format!("{server}.tool_timeout_sec"), "450".into());
    config(format!("{server}.default_tools_approval_mode"), toml_string("approve"));
    config("web_search".into(), toml_string("disabled"));
    // The ChatGPT apps and plugins of the user's account (Gmail, Drive, GitHub…) would
    // give the AI a second way into their services, around Beseem's approvals, journal
    // and daily limits (approvals are off).
    config("features.apps".into(), "false".into());
    config("features.plugins".into(), "false".into());
    // The MCP servers the user added to their Codex config, for the same reason: off for
    // Beseem's turns only (their file is left as it is), as Claude's `--strict-mcp-config`.
    for name in user_servers {
        config(format!("mcp_servers.{name}.enabled"), "false".into());
    }
    args
}

fn text_input(text: &str) -> Value {
    json!([{ "type": "text", "text": text, "text_elements": [] }])
}

/// What a request sent to the app server was for.
#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Initialize,
    Thread,
    Turn,
    Steer(String),
    Interrupt,
}

/// One turn's view of the app server's messages: turns notifications into provider
/// events and says what to send next. No I/O, so it is tested on its own.
#[derive(Default)]
pub struct TurnState {
    texts: HashMap<String, String>,
    steers: HashSet<String>,
    pub thread_id: Option<String>,
    pub turn_id: Option<String>,
    last_error: Option<String>,
    pub finished: bool,
}

impl TurnState {
    /// A notification of the app server. Items of other turns (none expected) are ignored.
    pub fn notification(&mut self, method: &str, params: &Value) -> Vec<ProviderEvent> {
        let mut out = Vec::new();
        let of_other_turn = || {
            let turn = params.get("turnId").and_then(Value::as_str);
            matches!((turn, self.turn_id.as_deref()), (Some(a), Some(b)) if a != b)
        };
        match method {
            "item/agentMessage/delta" if !of_other_turn() => {
                let id = params["itemId"].as_str().unwrap_or_default().to_string();
                let text = self.texts.entry(id.clone()).or_default();
                text.push_str(params["delta"].as_str().unwrap_or_default());
                out.push(ProviderEvent::Text { key: id, text: text.clone(), done: false });
            }
            "item/started" | "item/completed" if !of_other_turn() => {
                let item = &params["item"];
                let id = item["id"].as_str().unwrap_or_default().to_string();
                let done = method == "item/completed";
                match item["type"].as_str() {
                    Some("agentMessage") if done => {
                        self.texts.remove(&id);
                        out.push(ProviderEvent::Text { key: id, text: item["text"].as_str().unwrap_or_default().into(), done: true });
                    }
                    Some("mcpToolCall") => {
                        let status = match item["status"].as_str() {
                            Some("completed") => ToolCallStatus::Completed,
                            Some("failed") => ToolCallStatus::Failed,
                            _ => ToolCallStatus::Running,
                        };
                        out.push(ProviderEvent::Tool { key: id, name: item["tool"].as_str().unwrap_or("tool").into(), status });
                    }
                    // A message sent during the turn is now part of it.
                    Some("userMessage") => {
                        if let Some(client_id) = item["clientId"].as_str() {
                            if self.steers.remove(client_id) {
                                out.push(ProviderEvent::Steered(client_id.into()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            "thread/tokenUsage/updated" => {
                let total = &params["tokenUsage"]["total"];
                tracing::info!(
                    input = total["inputTokens"].as_u64(),
                    cache_read = total["cachedInputTokens"].as_u64(),
                    output = total["outputTokens"].as_u64(),
                    "codex thread usage"
                );
            }
            // Fatal errors also end the turn (turn/completed, failed); retried ones are noise.
            "error" if params["willRetry"] != true => {
                self.last_error = params.pointer("/error/message").and_then(Value::as_str).map(str::to_string);
            }
            "turn/completed" if !of_other_turn() => {
                let turn = &params["turn"];
                if self.turn_id.is_some() && turn["id"].as_str() != self.turn_id.as_deref() {
                    return out;
                }
                self.finished = true;
                match turn["status"].as_str() {
                    Some("completed") => out.push(ProviderEvent::Completed),
                    Some("interrupted") => {}
                    _ => {
                        let detail = turn
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .or_else(|| self.last_error.clone())
                            .unwrap_or_else(|| "failed".into());
                        out.push(ProviderEvent::Failed(friendly_error(ProviderKind::Codex, &detail)));
                    }
                }
            }
            _ => {}
        }
        out
    }

    /// A steering message sent to the turn, waiting for its item.
    fn steering(&mut self, id: &str) {
        self.steers.insert(id.into());
    }
}

/// Writes JSON-RPC messages to the app server.
struct Rpc {
    stdin: tokio::process::ChildStdin,
    next_id: i64,
    pending: HashMap<i64, Pending>,
}

impl Rpc {
    async fn write(&mut self, message: Value) -> anyhow::Result<()> {
        self.stdin.write_all(format!("{message}\n").as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value, purpose: Pending) -> anyhow::Result<()> {
        self.next_id += 1;
        self.pending.insert(self.next_id, purpose);
        self.write(json!({ "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params })).await
    }

    async fn steer(&mut self, state: &mut TurnState, message: Steer) -> anyhow::Result<()> {
        let (Some(thread), Some(turn)) = (state.thread_id.clone(), state.turn_id.clone()) else { return Ok(()) };
        state.steering(&message.id);
        let params = json!({ "threadId": thread, "expectedTurnId": turn, "clientUserMessageId": message.id, "input": text_input(&message.text) });
        self.request("turn/steer", params, Pending::Steer(message.id)).await
    }
}

/// The models of the account's subscription, from Codex's app server (`model/list`).
async fn subscription_models(executable: &super::executables::ResolvedExecutable, env: &std::collections::HashMap<String, String>) -> Option<Vec<ModelOption>> {
    let mut child = spawn_group(&executable.path, &["app-server".to_string()], env, None).ok()?;
    let mut stdin = child.inner().stdin.take()?;
    let stdout = child.inner().stdout.take()?;
    let requests = [
        serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "clientInfo": { "name": "beseem", "version": env!("CARGO_PKG_VERSION") } } }),
        serde_json::json!({ "jsonrpc": "2.0", "method": "initialized" }),
        serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "model/list", "params": {} }),
    ];
    for request in requests {
        stdin.write_all(format!("{request}\n").as_bytes()).await.ok()?;
    }
    stdin.flush().await.ok()?;
    let data = super::read_json_until(stdout, std::time::Duration::from_secs(20), |v| {
        (v["id"] == 2).then(|| v.pointer("/result/data").cloned().unwrap_or(Value::Null))
    })
    .await;
    drop(stdin);
    let _ = child.kill().await;
    let mut list = vec![ModelOption { id: String::new(), label: Message::new("model.default"), hint: None }];
    for m in data?.as_array()? {
        if m["hidden"].as_bool() == Some(true) {
            continue;
        }
        let Some(id) = m["model"].as_str().or_else(|| m["id"].as_str()) else { continue };
        let label = m["displayName"].as_str().unwrap_or(id);
        if m["isDefault"].as_bool() == Some(true) {
            list[0].hint = Some(Message::raw(label));
        }
        let hint = m["description"].as_str().filter(|d| !d.is_empty()).map(Message::raw);
        list.push(ModelOption { id: id.into(), label: Message::raw(label), hint });
    }
    (list.len() > 1).then_some(list)
}

impl ProviderAdapter for CodexAdapter {
    fn list_models<'a>(
        &'a self,
        account: &'a Account,
        executable: &'a super::executables::ResolvedExecutable,
        env: &'a std::collections::HashMap<String, String>,
    ) -> futures::future::BoxFuture<'a, Vec<ModelOption>> {
        Box::pin(async move { subscription_models(executable, env).await.unwrap_or_else(|| self.models(account)) })
    }

    /// The first listed "mini" model of this account, else the default model.
    fn fast_model(&self, account: &Account) -> String {
        super::pick_fast(&cached_models(account))
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::Codex
    }

    fn can_steer(&self) -> bool {
        true
    }

    fn models(&self, account: &Account) -> Vec<ModelOption> {
        let mut list = vec![ModelOption { id: String::new(), label: Message::new("model.default"), hint: Some(Message::new("model.hint.default")) }];
        list.extend(cached_models(account));
        list
    }

    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(async move {
            if let Err(error) = run(&input, &tx).await {
                if !input.cancel.is_cancelled() {
                    let _ = tx.send(ProviderEvent::Failed(friendly_error(ProviderKind::Codex, &format!("{error:#}")))).await;
                }
            }
        });
        rx
    }
}

async fn run(input: &TurnInput, tx: &mpsc::Sender<ProviderEvent>) -> anyhow::Result<()> {
    let mut env = input.env.clone();
    env.insert(TOKEN_ENV.into(), input.mcp_token.clone());
    if !input.executable.path_dirs.is_empty() {
        let key = env.keys().find(|k| k.eq_ignore_ascii_case("PATH")).cloned().unwrap_or_else(|| "PATH".into());
        let current = env.remove(&key).unwrap_or_default();
        let mut parts: Vec<PathBuf> = input.executable.path_dirs.clone();
        parts.extend(std::env::split_paths(&current));
        env.insert(key, std::env::join_paths(parts)?.to_string_lossy().into_owned());
    }

    let mut child = spawn_group(&input.executable.path, &app_server_args(input), &env, Some(&input.working_directory))?;
    let mut rpc = Rpc { stdin: child.inner().stdin.take().expect("piped stdin"), next_id: 0, pending: HashMap::new() };
    let mut stderr = child.inner().stderr.take().expect("piped stderr");
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });
    let mut lines = BufReader::new(child.inner().stdout.take().expect("piped stdout")).lines();
    let client = json!({ "name": "beseem", "title": "Beseem", "version": env!("CARGO_PKG_VERSION") });
    rpc.request("initialize", json!({ "clientInfo": client, "capabilities": { "experimentalApi": true, "requestAttestation": false } }), Pending::Initialize)
        .await?;

    let mut state = TurnState::default();
    // Messages sent before the turn has an id wait here.
    let mut early: Vec<Steer> = Vec::new();
    let mut steer = match &input.steer {
        Some(inbox) => Some(inbox.lock().await),
        None => None,
    };
    let send = |event: ProviderEvent| async { tx.send(event).await.is_ok() };
    loop {
        let next_steer = async {
            match steer.as_mut() {
                Some(inbox) if !state.finished => inbox.recv().await,
                _ => std::future::pending::<Option<Steer>>().await,
            }
        };
        tokio::select! {
            _ = input.cancel.cancelled() => {
                if let (Some(thread), Some(turn)) = (state.thread_id.clone(), state.turn_id.clone()) {
                    let _ = rpc.request("turn/interrupt", json!({ "threadId": thread, "turnId": turn }), Pending::Interrupt).await;
                }
                let _ = child.kill().await;
                return Ok(());
            }
            message = next_steer => match message {
                Some(message) if state.turn_id.is_some() => rpc.steer(&mut state, message).await?,
                Some(message) => early.push(message),
                None => steer = None,
            },
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                let method = value.get("method").and_then(Value::as_str);
                match (value.get("id"), method) {
                    // A request from the app server (approval, question…): nobody is there to answer.
                    (Some(id), Some(_)) => {
                        rpc.write(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Not supported by Beseem." } })).await?;
                    }
                    // A response to one of ours.
                    (Some(id), None) => {
                        let purpose = id.as_i64().and_then(|id| rpc.pending.remove(&id));
                        let error = value.pointer("/error/message").and_then(Value::as_str).map(str::to_string);
                        match (purpose, error) {
                            (Some(Pending::Initialize), None) => {
                                rpc.write(json!({ "jsonrpc": "2.0", "method": "initialized" })).await?;
                                let mut params = json!({
                                    "cwd": input.working_directory.to_string_lossy(),
                                    "approvalPolicy": "never",
                                    "sandbox": "read-only",
                                    "developerInstructions": input.instructions,
                                });
                                if !input.model.is_empty() {
                                    params["model"] = json!(input.model);
                                }
                                match &input.resume_session_id {
                                    Some(thread) => {
                                        params["threadId"] = json!(thread);
                                        rpc.request("thread/resume", params, Pending::Thread).await?;
                                    }
                                    None => rpc.request("thread/start", params, Pending::Thread).await?,
                                }
                            }
                            (Some(Pending::Thread), None) => {
                                let Some(thread) = value.pointer("/result/thread/id").and_then(Value::as_str).map(str::to_string) else {
                                    anyhow::bail!("Codex did not open a conversation.");
                                };
                                state.thread_id = Some(thread.clone());
                                if !send(ProviderEvent::Session(thread.clone())).await {
                                    break;
                                }
                                let params = json!({ "threadId": thread, "clientUserMessageId": "prompt", "input": text_input(&input.prompt) });
                                rpc.request("turn/start", params, Pending::Turn).await?;
                            }
                            (Some(Pending::Turn), None) => {
                                state.turn_id = value.pointer("/result/turn/id").and_then(Value::as_str).map(str::to_string);
                                for message in std::mem::take(&mut early) {
                                    rpc.steer(&mut state, message).await?;
                                }
                            }
                            // Too late for this turn: the message keeps its place in the queue.
                            (Some(Pending::Steer(id)), Some(error)) => {
                                state.steers.remove(&id);
                                tracing::debug!(%error, "steering refused");
                            }
                            (Some(Pending::Steer(_) | Pending::Interrupt), None) | (None, _) => {}
                            (Some(_), Some(error)) => {
                                let _ = tx.send(ProviderEvent::Failed(friendly_error(ProviderKind::Codex, &error))).await;
                                let _ = child.kill().await;
                                return Ok(());
                            }
                        }
                    }
                    (None, Some(method)) => {
                        let params = value.get("params").cloned().unwrap_or(Value::Null);
                        for event in state.notification(method, &params) {
                            if !send(event).await {
                                let _ = child.kill().await;
                                return Ok(());
                            }
                        }
                        if state.finished {
                            break;
                        }
                    }
                    (None, None) => {}
                }
            }
        }
    }
    // The app server keeps running between turns: this one is done.
    let _ = child.kill().await;
    if !state.finished {
        let status = child.wait().await?;
        let stderr = stderr_task.await.unwrap_or_default();
        let tail: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(5)..].join("\n");
        let detail = if tail.is_empty() { format!("Codex exited ({status}).") } else { tail };
        let _ = tx.send(ProviderEvent::Failed(friendly_error(ProviderKind::Codex, &detail))).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_app_server_notifications() {
        let mut state = TurnState { turn_id: Some("turn1".into()), ..Default::default() };
        let delta = |d: &str| json!({ "turnId": "turn1", "itemId": "m1", "delta": d });
        state.notification("item/agentMessage/delta", &delta("Fi"));
        assert_eq!(
            state.notification("item/agentMessage/delta", &delta("ni")),
            vec![ProviderEvent::Text { key: "m1".into(), text: "Fini".into(), done: false }]
        );
        assert_eq!(
            state.notification("item/completed", &json!({ "turnId": "turn1", "item": { "type": "agentMessage", "id": "m1", "text": "Fini." } })),
            vec![ProviderEvent::Text { key: "m1".into(), text: "Fini.".into(), done: true }]
        );
        assert_eq!(
            state.notification("item/started", &json!({ "turnId": "turn1", "item": { "type": "mcpToolCall", "id": "c1", "tool": "view_write", "status": "inProgress" } })),
            vec![ProviderEvent::Tool { key: "c1".into(), name: "view_write".into(), status: ToolCallStatus::Running }]
        );
        // Items of another turn are not ours.
        assert!(state.notification("item/completed", &json!({ "turnId": "turn0", "item": { "type": "agentMessage", "id": "x", "text": "old" } })).is_empty());
        assert_eq!(state.notification("turn/completed", &json!({ "turn": { "id": "turn1", "status": "completed" } })), vec![ProviderEvent::Completed]);
        assert!(state.finished);
    }

    #[test]
    fn a_steering_message_is_confirmed_by_its_item() {
        let mut state = TurnState { turn_id: Some("t".into()), ..Default::default() };
        let item = |client: &str| json!({ "turnId": "t", "item": { "type": "userMessage", "id": "u", "clientId": client, "content": [] } });
        // The turn's own prompt is not a steering message.
        assert!(state.notification("item/started", &item("prompt")).is_empty());
        state.steering("r2");
        assert_eq!(state.notification("item/started", &item("r2")), vec![ProviderEvent::Steered("r2".into())]);
        assert!(state.notification("item/completed", &item("r2")).is_empty(), "confirmed once");
    }

    #[test]
    fn the_accounts_chatgpt_apps_and_plugins_are_off() {
        let args = args_for("http://127.0.0.1:9/mcp", &[]);
        let configs: Vec<&str> = args.windows(2).filter(|w| w[0] == "--config").map(|w| w[1].as_str()).collect();
        assert!(configs.contains(&"features.apps=false") && configs.contains(&"features.plugins=false"), "{configs:?}");
    }

    #[test]
    fn the_users_own_mcp_servers_are_off_for_beseems_turns() {
        let config = format!(
            "model = \"gpt-5\"\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n[mcp_servers.github.env]\nTOKEN = \"x\"\n\
             [mcp_servers.notes-db]\nurl = \"http://x\"\n[mcp_servers.{MCP_SERVER_NAME}]\nurl = \"http://old\"\n[mcp_servers.\"bad.name\"]\ncommand = \"x\"\n"
        );
        let mut servers = servers_in(&config);
        servers.sort();
        assert_eq!(servers, vec!["github".to_string(), "notes-db".to_string()]);
        assert!(servers_in("not = [toml").is_empty() && servers_in("model = \"x\"").is_empty());

        let args = args_for("http://127.0.0.1:9/mcp", &servers);
        let configs: Vec<&str> = args.windows(2).filter(|w| w[0] == "--config").map(|w| w[1].as_str()).collect();
        assert!(configs.contains(&"mcp_servers.github.enabled=false") && configs.contains(&"mcp_servers.notes-db.enabled=false"), "{configs:?}");
    }

    #[test]
    fn a_failed_turn_reports_its_error() {
        let mut state = TurnState::default();
        state.notification("error", &json!({ "willRetry": true, "error": { "message": "reconnecting" } }));
        state.notification("error", &json!({ "willRetry": false, "error": { "message": "401 Unauthorized" } }));
        let events = state.notification("turn/completed", &json!({ "turn": { "id": "t", "status": "failed", "error": null } }));
        assert!(matches!(&events[0], ProviderEvent::Failed(m) if m.key == "provider.not_logged_in"));
        let mut state = TurnState::default();
        assert!(state.notification("turn/completed", &json!({ "turn": { "id": "t", "status": "interrupted" } })).is_empty());
    }
}
