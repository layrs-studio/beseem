//! AI providers: Claude Code and Codex, driven through their CLIs with the user's own
//! login, plus a simulated provider for tests and demos.

pub mod accounts;
pub mod claude;
pub mod codex;
pub mod env;
pub mod executables;
pub mod fake;
pub mod process;
pub mod runtimes;

use crate::tools::ViewToolkit;
use beseem_core::rpc::ModelOption;
use beseem_core::{Account, Message, ProviderKind, ToolCallStatus};
use executables::ResolvedExecutable;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Normalized stream of a provider turn.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderEvent {
    /// The provider's conversation id, to resume it on the next turn.
    Session(String),
    /// Text of one assistant message so far (full text, not a delta).
    Text { key: String, text: String, done: bool },
    Tool { key: String, name: String, status: ToolCallStatus },
    Completed,
    Failed(Message),
    /// The provider took a steering message (by its id) into the running turn.
    Steered(String),
}

/// A message for a turn already running ("steering").
#[derive(Debug, Clone, PartialEq)]
pub struct Steer {
    /// The queued run that carried the message.
    pub id: String,
    pub text: String,
}

/// Steering messages of one run, shared by its attempts (a retry gets the rest).
pub type SteerInbox = Arc<tokio::sync::Mutex<mpsc::Receiver<Steer>>>;

pub struct TurnInput {
    pub account: Account,
    pub executable: ResolvedExecutable,
    /// Provider model id; empty = provider default.
    pub model: String,
    /// Appended to the provider's own system prompt.
    pub instructions: String,
    pub prompt: String,
    pub resume_session_id: Option<String>,
    /// Beseem's tools, also reachable over `mcp_url` with `mcp_token`.
    pub toolkit: Arc<ViewToolkit>,
    pub mcp_url: String,
    pub mcp_token: String,
    /// Folder dedicated to the view.
    pub working_directory: PathBuf,
    /// Environment of the provider process (account home, cleaned variables).
    pub env: HashMap<String, String>,
    pub cancel: CancellationToken,
    /// Messages sent during the turn, for providers that can take them (`can_steer`).
    pub steer: Option<SteerInbox>,
}

pub trait ProviderAdapter: Send + Sync {
    fn kind(&self) -> ProviderKind;
    /// Takes messages into a running turn. Otherwise they wait for the next turn.
    fn can_steer(&self) -> bool {
        false
    }
    /// Models known without asking the CLI (fallback).
    fn models(&self, account: &Account) -> Vec<ModelOption>;
    /// Models of this account's subscription, as its CLI reports them (no model call).
    fn list_models<'a>(
        &'a self,
        account: &'a Account,
        _executable: &'a ResolvedExecutable,
        _env: &'a HashMap<String, String>,
    ) -> futures::future::BoxFuture<'a, Vec<ModelOption>> {
        Box::pin(async move { self.models(account) })
    }
    /// Model id of the provider's fast, economical model ("" = the default model).
    fn fast_model(&self, _account: &Account) -> String {
        String::new()
    }
    /// Model id of the provider's balanced model ("" = the default model).
    fn balanced_model(&self, account: &Account) -> String {
        pick_balanced(&self.models(account))
    }
    /// Starts the turn; events arrive on the receiver, which closes when the turn ends.
    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent>;
}

pub type Adapters = HashMap<ProviderKind, Arc<dyn ProviderAdapter>>;

/// The fast, economical model among a subscription's models ("" = none found).
pub fn pick_fast(models: &[ModelOption]) -> String {
    let score = |m: &ModelOption| {
        let id = m.id.to_lowercase();
        let hint = m.hint.as_ref().and_then(|h| h.params.get("text")).map(|t| t.to_lowercase()).unwrap_or_default();
        let mut score = 0;
        if ["mini", "nano", "luna", "haiku", "flash"].iter().any(|k| id.contains(k)) {
            score += 3;
        }
        if ["affordable", "cheap", "fastest", "easier", "quick"].iter().any(|k| hint.contains(k)) {
            score += 2;
        }
        if ["legacy", "previous"].iter().any(|k| hint.contains(k)) {
            score -= 3;
        }
        score
    };
    models.iter().filter(|m| !m.id.is_empty()).map(|m| (score(m), m)).filter(|(s, _)| *s > 0).max_by_key(|(s, _)| *s).map(|(_, m)| m.id.clone()).unwrap_or_default()
}

/// The balanced model among a subscription's models: between the most capable and the
/// fast one (Sonnet; Sol, else Terra), current generation first ("" = none found).
pub fn pick_balanced(models: &[ModelOption]) -> String {
    let score = |m: &ModelOption| {
        let id = m.id.to_lowercase();
        let hint = m.hint.as_ref().and_then(|h| h.params.get("text")).map(|t| t.to_lowercase()).unwrap_or_default();
        let mut score = 0;
        if id.contains("sonnet") || id.split(['-', '.', '_']).any(|part| part == "sol") {
            score += 4;
        } else if id.contains("terra") {
            score += 2;
        }
        if score > 0 && ["legacy", "previous"].iter().any(|k| hint.contains(k)) {
            score -= 1;
        }
        score
    };
    // The first listed wins a tie: lists put the newest generation first.
    let mut best: Option<(i32, &ModelOption)> = None;
    for model in models.iter().filter(|m| !m.id.is_empty()) {
        let s = score(model);
        if s > 0 && best.is_none_or(|(b, _)| s > b) {
            best = Some((s, model));
        }
    }
    best.map(|(_, m)| m.id.clone()).unwrap_or_default()
}

/// Reads JSON lines from a child's stdout until `done` returns a value, or the time runs out.
pub async fn read_json_until<T>(
    stdout: tokio::process::ChildStdout,
    timeout: std::time::Duration,
    mut done: impl FnMut(&serde_json::Value) -> Option<T>,
) -> Option<T> {
    use tokio::io::AsyncBufReadExt;
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let read = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) {
                if let Some(found) = done(&value) {
                    return Some(found);
                }
            }
        }
        None
    };
    tokio::time::timeout(timeout, read).await.ok().flatten()
}

/// Provider errors meaning the conversation to resume no longer exists.
pub fn is_lost_session(message: &Message) -> bool {
    let re = regex::Regex::new(
        r"(?i)no conversation found|no rollout found|(session|thread|conversation)[^.]{0,40}(not found|does not exist)|not found[^.]{0,20}(session|thread)",
    )
    .expect("valid regex");
    message.params.get("detail").or_else(|| message.params.get("text")).is_some_and(|raw| re.is_match(raw))
}

/// Turns a provider's raw error into a message for the user; the raw text is kept as `detail`.
pub fn friendly_error(provider: ProviderKind, raw: &str) -> Message {
    let lower = raw.to_lowercase();
    let key = if lower.contains("log in") || lower.contains("login") || lower.contains("authenticat") || lower.contains("401") || lower.contains("unauthorized") {
        "provider.not_logged_in"
    } else if lower.contains("usage limit") || lower.contains("rate limit") || lower.contains("429") {
        "provider.usage_limit"
    } else {
        "provider.error"
    };
    Message::new(key).with("provider", provider.display_name()).with("detail", raw.trim())
}

/// The simulated memory agent: files each item of the prompt through the real tools,
/// updating the nodes a known source fed, else creating one node per item named after
/// its first words. Deterministic, for tests and demos.
pub async fn fake_memory_turn(toolkit: &ViewToolkit, prompt: &str) -> String {
    let mut filed = 0;
    for part in prompt.split("\n## Item ").skip(1) {
        let id = part.lines().next().unwrap_or_default().trim().to_string();
        let begin = format!("----- begin item {id} -----\n");
        let end = format!("\n----- end item {id} -----");
        let content = part.split(&begin).nth(1).and_then(|rest| rest.split(&end).next()).unwrap_or_default();
        let first_line = content.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim();
        let short: String = first_line.chars().take(300).collect();
        let fed: Vec<String> = part
            .split("it fed these nodes")
            .nth(1)
            .map(|rest| rest.lines().skip(1).take_while(|l| l.starts_with("  - [")).filter_map(|l| l.trim_start_matches("  - [").split(']').next()).map(str::to_string).collect())
            .unwrap_or_default();
        let changes: Vec<serde_json::Value> = if fed.is_empty() {
            let title: String = first_line.split_whitespace().take(4).collect::<Vec<_>>().join(" ");
            vec![serde_json::json!({ "op": "create", "title": title, "short": short, "long": content, "items": [id] })]
        } else {
            fed.iter().map(|node| serde_json::json!({ "op": "update", "id": node, "short": short, "long": content, "items": [id] })).collect()
        };
        if !toolkit.call("memory_write", serde_json::json!({ "changes": changes })).await.is_error {
            filed += 1;
        }
    }
    format!("Filed {filed} items.")
}

/// The simulated consolidation, through the real tools: it reads the history and the
/// deleted nodes, restores those deleted by mistake (their reason says "mistake" or
/// "erreur") and gives the changed nodes whose title starts in lower case a capital.
/// Deterministic, for tests and demos.
pub async fn fake_consolidation_turn(toolkit: &ViewToolkit) -> String {
    let ids_of = |text: &str| -> Vec<(String, String)> {
        text.lines()
            .filter_map(|l| l.strip_prefix("- ["))
            .filter_map(|l| l.split_once("] ").map(|(id, rest)| (id.to_string(), rest.to_string())))
            .collect()
    };
    let deleted = toolkit.call("memory_deleted", serde_json::json!({})).await.text;
    let mut changes: Vec<serde_json::Value> = Vec::new();
    let mut restored: Vec<String> = Vec::new();
    for (id, rest) in ids_of(&deleted) {
        let reason = rest.rsplit(": ").next().unwrap_or_default().to_lowercase();
        if reason.contains("mistake") || reason.contains("erreur") {
            changes.push(serde_json::json!({ "op": "restore", "id": id }));
            restored.push(id);
        }
    }
    let history = toolkit.call("memory_history", serde_json::json!({})).await.text;
    let mut tidied = 0;
    for (id, rest) in ids_of(&history) {
        if rest.contains(" — DELETED") && !restored.contains(&id) {
            continue;
        }
        let title = rest.split(" (in: ").next().unwrap_or_default();
        let mut chars = title.chars();
        if let Some(first) = chars.next().filter(|c| c.is_lowercase()) {
            let capital: String = first.to_uppercase().chain(chars).collect();
            changes.push(serde_json::json!({ "op": "update", "id": id, "title": capital }));
            tidied += 1;
        }
    }
    let summary = if !changes.is_empty() && toolkit.call("memory_write", serde_json::json!({ "changes": changes })).await.is_error {
        "Nothing could be changed.".to_string()
    } else {
        format!("Restored {} deleted nodes, tidied {tidied} titles.", restored.len())
    };
    toolkit.call("consolidation_done", serde_json::json!({ "summary": summary })).await;
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_lost_sessions_only() {
        let error = |raw| friendly_error(ProviderKind::Claude, raw);
        assert!(is_lost_session(&error("No conversation found with session ID: abc")));
        assert!(is_lost_session(&error("thread 019a not found")));
        assert!(is_lost_session(&error("no rollout found for thread id 019a")));
        assert!(!is_lost_session(&error("429 rate limit reached")));
        assert_eq!(error("401 Unauthorized").key, "provider.not_logged_in");
        assert_eq!(error("usage limit reached").key, "provider.usage_limit");
    }
}

#[cfg(test)]
mod balanced_tests {
    use super::*;

    fn option(id: &str, hint: &str) -> ModelOption {
        ModelOption { id: id.into(), label: Message::raw(id), hint: Some(Message::raw(hint)) }
    }

    #[test]
    fn the_balanced_model_is_the_current_sol_or_sonnet() {
        let codex = [
            option("gpt-6.2-sol", "Fast, go-to model for coding and everyday work."),
            option("gpt-6.2-astra", "Our most capable model for complex coding and professional work."),
            option("gpt-6.1-terra", "Efficient model that excels at visual understanding and computer use."),
            option("gpt-6.1-sol", "Previous generation model for coding and everyday work."),
            option("gpt-6-luna", "Fast and affordable model for easier tasks."),
        ];
        assert_eq!(pick_balanced(&codex), "gpt-6.2-sol");
        assert_eq!(pick_balanced(&codex[1..3]), "gpt-6.1-terra");
        assert_eq!(pick_balanced(&[option("opus", ""), option("sonnet", ""), option("haiku", "")]), "sonnet");
        assert_eq!(pick_balanced(&[option("console-model", "")]), "");
    }
}
