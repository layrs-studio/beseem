//! Claude Code, driven directly through its CLI (`claude -p` with stream-json in and
//! out), logged in with the user's own account. Like T3 Code, Claude Code keeps its
//! own system prompt; Beseem's instructions are appended. Built-in tools (files,
//! shell, web) are disabled; Beseem's tools are reached over the MCP endpoint.

use super::process::spawn_group;
use super::{friendly_error, ProviderAdapter, ProviderEvent, Steer, TurnInput};
use crate::tools::{all_tool_names, MCP_SERVER_NAME};
use beseem_core::rpc::ModelOption;
use beseem_core::{Account, Message, ProviderKind, ToolCallStatus};
use serde_json::{json, Value};
use std::collections::HashMap;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

pub struct ClaudeAdapter;

fn models() -> Vec<ModelOption> {
    let mut list = vec![ModelOption { id: String::new(), label: Message::new("model.default"), hint: Some(Message::new("model.hint.default")) }];
    list.extend([("opus", "Claude Opus", "model.hint.most_capable"), ("sonnet", "Claude Sonnet", "model.hint.balanced"), ("haiku", "Claude Haiku", "model.hint.fast")].map(
        |(id, label, hint)| ModelOption { id: id.into(), label: Message::raw(label), hint: Some(Message::new(hint)) },
    ));
    list
}

/// Command-line arguments for one turn.
pub fn turn_args(input: &TurnInput, mcp_config: &str, instructions_file: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        // Echoes each user message when the model takes it: how steering is confirmed.
        "--replay-user-messages",
        "--permission-mode",
        "dontAsk",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--mcp-config",
        mcp_config,
        "--append-system-prompt-file",
        instructions_file,
        "--tools",
        "",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push("--allowedTools".into());
    args.extend(all_tool_names().into_iter().map(|name| format!("mcp__{MCP_SERVER_NAME}__{name}")));
    if !input.model.is_empty() {
        args.extend(["--model".into(), input.model.clone()]);
    }
    if let Some(session) = &input.resume_session_id {
        args.extend(["--resume".into(), session.clone()]);
    }
    args
}

/// Turns Claude Code's stream-json lines into provider events.
#[derive(Default)]
pub struct StreamParser {
    message_id: String,
    texts: HashMap<u64, (String, String)>,
    tool_names: HashMap<String, String>,
    pub saw_result: bool,
}

fn strip_prefix(name: &str) -> String {
    name.strip_prefix(&format!("mcp__{MCP_SERVER_NAME}__")).unwrap_or(name).to_string()
}

impl StreamParser {
    pub fn parse(&mut self, line: &Value) -> Vec<ProviderEvent> {
        let mut out = Vec::new();
        // Frames of sub-agents are not shown.
        if line.get("parent_tool_use_id").is_some_and(|v| !v.is_null()) {
            return out;
        }
        match line.get("type").and_then(Value::as_str) {
            Some("system") if line.get("subtype").and_then(Value::as_str) == Some("init") => {
                if let Some(id) = line.get("session_id").and_then(Value::as_str) {
                    out.push(ProviderEvent::Session(id.into()));
                }
            }
            Some("stream_event") => {
                let event = &line["event"];
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
                match event.get("type").and_then(Value::as_str) {
                    Some("message_start") => {
                        if let Some(id) = event.pointer("/message/id").and_then(Value::as_str) {
                            self.message_id = id.into();
                        }
                        self.texts.clear();
                    }
                    Some("content_block_start") if event.pointer("/content_block/type").and_then(Value::as_str) == Some("text") => {
                        self.texts.insert(index, (format!("{}:{index}", self.message_id), String::new()));
                    }
                    Some("content_block_delta") if event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta") => {
                        if let Some((key, text)) = self.texts.get_mut(&index) {
                            text.push_str(event.pointer("/delta/text").and_then(Value::as_str).unwrap_or_default());
                            out.push(ProviderEvent::Text { key: key.clone(), text: text.clone(), done: false });
                        }
                    }
                    Some("content_block_stop") => {
                        if let Some((key, text)) = self.texts.remove(&index) {
                            out.push(ProviderEvent::Text { key, text, done: true });
                        }
                    }
                    _ => {}
                }
            }
            Some("assistant") => {
                for block in line.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
                    if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                        let id = block.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
                        let name = strip_prefix(block.get("name").and_then(Value::as_str).unwrap_or("tool"));
                        self.tool_names.insert(id.clone(), name.clone());
                        out.push(ProviderEvent::Tool { key: id, name, status: ToolCallStatus::Running });
                    }
                }
            }
            Some("user") => {
                for block in line.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
                    if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                        let id = block.get("tool_use_id").and_then(Value::as_str).unwrap_or_default().to_string();
                        let name = self.tool_names.get(&id).cloned().unwrap_or_else(|| "tool".into());
                        let failed = block.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                        out.push(ProviderEvent::Tool {
                            key: id,
                            name,
                            status: if failed { ToolCallStatus::Failed } else { ToolCallStatus::Completed },
                        });
                    }
                }
            }
            Some("result") => {
                self.saw_result = true;
                let ok = line.get("subtype").and_then(Value::as_str) == Some("success")
                    && !line.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                if ok {
                    out.push(ProviderEvent::Completed);
                } else {
                    let detail = line
                        .get("result")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| line.get("errors").map(|e| e.to_string()))
                        .unwrap_or_else(|| line.get("subtype").and_then(Value::as_str).unwrap_or("error").to_string());
                    out.push(ProviderEvent::Failed(friendly_error(ProviderKind::Claude, &detail)));
                }
            }
            _ => {}
        }
        out
    }
}

/// The models of the account's subscription: Claude Code answers an `initialize` control
/// request with them, without calling a model. Aliases only (default, opus, sonnet…):
/// pinned older versions are left out.
async fn subscription_models(executable: &super::executables::ResolvedExecutable, env: &HashMap<String, String>) -> Option<Vec<ModelOption>> {
    let args: Vec<String> = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--setting-sources", "", "--strict-mcp-config"]
        .into_iter()
        .map(String::from)
        .collect();
    let mut child = spawn_group(&executable.path, &args, env, None).ok()?;
    let mut stdin = child.inner().stdin.take()?;
    let stdout = child.inner().stdout.take()?;
    let request = json!({ "type": "control_request", "request_id": "beseem-models", "request": { "subtype": "initialize" } });
    stdin.write_all(format!("{request}\n").as_bytes()).await.ok()?;
    stdin.flush().await.ok()?;
    let models = super::read_json_until(stdout, std::time::Duration::from_secs(20), |v| {
        (v["type"] == "control_response").then(|| v.pointer("/response/response/models").cloned().unwrap_or(Value::Null))
    })
    .await;
    drop(stdin);
    let _ = child.kill().await;
    let mut list = Vec::new();
    for m in models?.as_array()? {
        let value = m["value"].as_str().unwrap_or_default();
        let description = m["description"].as_str().filter(|d| !d.is_empty()).map(Message::raw);
        if value == "default" {
            list.insert(0, ModelOption { id: String::new(), label: Message::new("model.default"), hint: description });
        } else if !value.is_empty() && !value.starts_with("claude-") {
            let label = m["displayName"].as_str().unwrap_or(value);
            list.push(ModelOption { id: value.into(), label: Message::raw(label), hint: description });
        }
    }
    (list.len() > 1).then_some(list)
}

impl ProviderAdapter for ClaudeAdapter {
    fn list_models<'a>(
        &'a self,
        _account: &'a Account,
        executable: &'a super::executables::ResolvedExecutable,
        env: &'a HashMap<String, String>,
    ) -> futures::future::BoxFuture<'a, Vec<ModelOption>> {
        Box::pin(async move { subscription_models(executable, env).await.unwrap_or_else(models) })
    }

    fn fast_model(&self, _account: &Account) -> String {
        "haiku".into()
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::Claude
    }

    fn can_steer(&self) -> bool {
        true
    }

    fn models(&self, _account: &Account) -> Vec<ModelOption> {
        models()
    }

    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(async move {
            if let Err(error) = run(&input, &tx).await {
                if !input.cancel.is_cancelled() {
                    let _ = tx.send(ProviderEvent::Failed(friendly_error(ProviderKind::Claude, &format!("{error:#}")))).await;
                }
            }
        });
        rx
    }
}

async fn run(input: &TurnInput, tx: &mpsc::Sender<ProviderEvent>) -> anyhow::Result<()> {
    // Secrets and long texts go through files in the view's folder, not the command line.
    let dir = &input.working_directory;
    // One pair of files per turn: a task and a conversation of the same view can run at once.
    let turn = uuid::Uuid::new_v4().simple().to_string();
    let mcp_path = dir.join(format!(".beseem-mcp-{turn}.json"));
    let instructions_path = dir.join(format!(".beseem-instructions-{turn}.md"));
    let mcp_config = json!({
        "mcpServers": {
            MCP_SERVER_NAME: {
                "type": "http",
                "url": input.mcp_url,
                "headers": { "Authorization": format!("Bearer {}", input.mcp_token) },
            }
        }
    });
    tokio::fs::write(&mcp_path, mcp_config.to_string()).await?;
    tokio::fs::write(&instructions_path, &input.instructions).await?;
    let _cleanup = scopeguard(vec![mcp_path.clone(), instructions_path.clone()]);

    let args = turn_args(input, &mcp_path.to_string_lossy(), &instructions_path.to_string_lossy());
    let mut child = spawn_group(&input.executable.path, &args, &input.env, Some(dir))?;
    let mut stdin = Some(child.inner().stdin.take().expect("piped stdin"));
    write_user(&mut stdin, &input.prompt).await?;
    // Stdin stays open while the turn runs so messages sent meanwhile reach the model at
    // its next step. Claude Code echoes each message it takes; once every message written
    // is taken and a result arrives, stdin closes and Claude Code exits.
    let mut steer = match &input.steer {
        Some(inbox) => Some(inbox.lock().await),
        None => None,
    };
    let mut written = 1usize;
    let mut taken = 0usize;
    let mut waiting: std::collections::VecDeque<String> = Default::default();

    let mut stderr = child.inner().stderr.take().expect("piped stderr");
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });
    let mut lines = BufReader::new(child.inner().stdout.take().expect("piped stdout")).lines();
    let mut parser = StreamParser::default();
    loop {
        let next_steer = async {
            match steer.as_mut() {
                Some(inbox) if stdin.is_some() => inbox.recv().await,
                _ => std::future::pending::<Option<Steer>>().await,
            }
        };
        tokio::select! {
            _ = input.cancel.cancelled() => {
                let _ = child.kill().await;
                return Ok(());
            }
            message = next_steer => match message {
                Some(message) => {
                    write_user(&mut stdin, &message.text).await?;
                    written += 1;
                    waiting.push_back(message.id);
                }
                None => steer = None,
            },
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                let mut events = parser.parse(&value);
                if value["type"] == "user" && value["isReplay"] == true {
                    taken += 1;
                    if taken > 1 {
                        if let Some(id) = waiting.pop_front() {
                            events.push(ProviderEvent::Steered(id));
                        }
                    }
                }
                if value["type"] == "result" {
                    let usage = &value["usage"];
                    tracing::info!(
                        input = usage["input_tokens"].as_u64(),
                        cache_read = usage["cache_read_input_tokens"].as_u64(),
                        cache_write = usage["cache_creation_input_tokens"].as_u64(),
                        output = usage["output_tokens"].as_u64(),
                        "claude turn usage"
                    );
                    if taken >= written || stdin.is_none() {
                        // Done: no more messages accepted, Claude Code exits.
                        stdin = None;
                        steer = None;
                    } else {
                        // A message arrived after the model's last step: it answers it
                        // in a follow-up turn of the same process.
                        events.retain(|e| *e != ProviderEvent::Completed);
                        parser.saw_result = false;
                    }
                }
                for event in events {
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
    if !parser.saw_result {
        let tail: String = stderr.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        let detail = if tail.trim().is_empty() { format!("Claude Code exited ({status}).") } else { tail };
        let _ = tx.send(ProviderEvent::Failed(friendly_error(ProviderKind::Claude, &detail))).await;
    }
    Ok(())
}

/// Writes one user message on Claude Code's stdin (stream-json input).
async fn write_user(stdin: &mut Option<tokio::process::ChildStdin>, text: &str) -> anyhow::Result<()> {
    if let Some(pipe) = stdin.as_mut() {
        let message = json!({ "type": "user", "message": { "role": "user", "content": text } });
        pipe.write_all(format!("{message}\n").as_bytes()).await?;
        pipe.flush().await?;
    }
    Ok(())
}

/// Removes files when dropped.
fn scopeguard(paths: Vec<std::path::PathBuf>) -> impl Drop {
    struct Guard(Vec<std::path::PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            for p in &self.0 {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    Guard(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_turn() {
        let lines = [
            json!({"type":"system","subtype":"init","session_id":"s1"}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m1"}}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_start","index":0,"content_block":{"type":"text"}}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Bon"}}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"jour"}}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_stop","index":0}}),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__beseem__view_write"}]}}),
            json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":"ok"}),
        ];
        let mut parser = StreamParser::default();
        let events: Vec<_> = lines.iter().flat_map(|l| parser.parse(l)).collect();
        assert_eq!(events[0], ProviderEvent::Session("s1".into()));
        assert_eq!(events[2], ProviderEvent::Text { key: "m1:0".into(), text: "Bonjour".into(), done: false });
        assert_eq!(events[3], ProviderEvent::Text { key: "m1:0".into(), text: "Bonjour".into(), done: true });
        assert_eq!(events[4], ProviderEvent::Tool { key: "t1".into(), name: "view_write".into(), status: ToolCallStatus::Running });
        assert_eq!(events[5], ProviderEvent::Tool { key: "t1".into(), name: "view_write".into(), status: ToolCallStatus::Completed });
        assert_eq!(events[6], ProviderEvent::Completed);
    }

    #[test]
    fn reports_a_failed_result() {
        let mut parser = StreamParser::default();
        let events = parser.parse(&json!({"type":"result","subtype":"error_during_execution","is_error":true,"errors":["boom"]}));
        assert!(matches!(&events[0], ProviderEvent::Failed(m) if m.params["detail"].contains("boom")));
    }
}
