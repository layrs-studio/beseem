//! Codex, driven directly through `codex exec --experimental-json` (the same command
//! the Codex SDK runs), logged in with the user's own account. The sandbox is
//! read-only without network, approvals are off, and Beseem's tools are reached over
//! the MCP endpoint, pre-approved since they only touch the turn's view.

use super::process::spawn_group;
use super::{friendly_error, ProviderAdapter, ProviderEvent, TurnInput};
use crate::tools::MCP_SERVER_NAME;
use beseem_core::rpc::ModelOption;
use beseem_core::{Account, Message, ProviderKind, ToolCallStatus};
use serde_json::Value;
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

pub fn turn_args(input: &TurnInput) -> Vec<String> {
    let server = format!("mcp_servers.{MCP_SERVER_NAME}");
    let mut args: Vec<String> = vec!["exec".into(), "--experimental-json".into()];
    let mut config = |key: String, value: String| {
        args.push("--config".into());
        args.push(format!("{key}={value}"));
    };
    config("developer_instructions".into(), toml_string(&input.instructions));
    config(format!("{server}.url"), toml_string(&input.mcp_url));
    config(format!("{server}.bearer_token_env_var"), toml_string(TOKEN_ENV));
    config(format!("{server}.tool_timeout_sec"), "120".into());
    config(format!("{server}.default_tools_approval_mode"), toml_string("approve"));
    config("web_search".into(), toml_string("disabled"));
    config("approval_policy".into(), toml_string("never"));
    if !input.model.is_empty() {
        args.extend(["--model".into(), input.model.clone()]);
    }
    args.extend([
        "--sandbox".into(),
        "read-only".into(),
        "--cd".into(),
        input.working_directory.to_string_lossy().into_owned(),
        "--skip-git-repo-check".into(),
    ]);
    if let Some(thread) = &input.resume_session_id {
        args.extend(["resume".into(), thread.clone()]);
    }
    args
}

/// Maps one JSONL event of `codex exec` to provider events.
pub fn parse_event(event: &Value) -> Option<ProviderEvent> {
    match event.get("type")?.as_str()? {
        "thread.started" => Some(ProviderEvent::Session(event.get("thread_id")?.as_str()?.into())),
        kind @ ("item.started" | "item.updated" | "item.completed") => {
            let item = event.get("item")?;
            let id = item.get("id")?.as_str()?.to_string();
            match item.get("type")?.as_str()? {
                "agent_message" => Some(ProviderEvent::Text {
                    key: id,
                    text: item.get("text").and_then(Value::as_str).unwrap_or_default().into(),
                    done: kind == "item.completed",
                }),
                "mcp_tool_call" => {
                    let status = match item.get("status").and_then(Value::as_str) {
                        Some("completed") => ToolCallStatus::Completed,
                        Some("failed") => ToolCallStatus::Failed,
                        _ => ToolCallStatus::Running,
                    };
                    Some(ProviderEvent::Tool { key: id, name: item.get("tool")?.as_str()?.into(), status })
                }
                // Non-fatal notices (a fatal error ends the turn with turn.failed): log, don't show.
                "error" => {
                    if kind == "item.completed" {
                        let notice = item.get("message").and_then(|m| m.as_str()).unwrap_or_default();
                        tracing::warn!(notice, "codex notice");
                    }
                    None
                }
                _ => None,
            }
        }
        "turn.completed" => Some(ProviderEvent::Completed),
        "turn.failed" => Some(ProviderEvent::Failed(friendly_error(
            ProviderKind::Codex,
            event.pointer("/error/message").and_then(Value::as_str).unwrap_or("failed"),
        ))),
        "error" => Some(ProviderEvent::Failed(friendly_error(
            ProviderKind::Codex,
            event.get("message").and_then(Value::as_str).unwrap_or("failed"),
        ))),
        _ => None,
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

    let mut child = spawn_group(&input.executable.path, &turn_args(input), &env, Some(&input.working_directory))?;
    let mut stdin = child.inner().stdin.take().expect("piped stdin");
    stdin.write_all(input.prompt.as_bytes()).await?;
    drop(stdin);

    let mut stderr = child.inner().stderr.take().expect("piped stderr");
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });
    let mut lines = BufReader::new(child.inner().stdout.take().expect("piped stdout")).lines();
    let mut finished = false;
    loop {
        tokio::select! {
            _ = input.cancel.cancelled() => {
                let _ = child.kill().await;
                return Ok(());
            }
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(event) = parse_event(&value) {
                    finished |= matches!(event, ProviderEvent::Completed | ProviderEvent::Failed(_));
                    if tx.send(event).await.is_err() {
                        let _ = child.kill().await;
                        return Ok(());
                    }
                }
            }
        }
    }
    let status = child.wait().await?;
    let stderr = stderr_task.await.unwrap_or_default();
    if !finished {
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
    use serde_json::json;

    #[test]
    fn maps_codex_events() {
        assert_eq!(parse_event(&json!({"type":"thread.started","thread_id":"t1"})), Some(ProviderEvent::Session("t1".into())));
        assert_eq!(
            parse_event(&json!({"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"Fini"}})),
            Some(ProviderEvent::Text { key: "i1".into(), text: "Fini".into(), done: true })
        );
        assert_eq!(
            parse_event(&json!({"type":"item.started","item":{"id":"c1","type":"mcp_tool_call","server":"beseem","tool":"view_write","status":"in_progress"}})),
            Some(ProviderEvent::Tool { key: "c1".into(), name: "view_write".into(), status: ToolCallStatus::Running })
        );
        assert_eq!(parse_event(&json!({"type":"item.completed","item":{"id":"e","type":"error","message":"x"}})), None);
        assert_eq!(parse_event(&json!({"type":"turn.completed","usage":{}})), Some(ProviderEvent::Completed));
        assert!(matches!(parse_event(&json!({"type":"turn.failed","error":{"message":"401 Unauthorized"}})), Some(ProviderEvent::Failed(m)) if m.key == "provider.not_logged_in"));
    }
}
