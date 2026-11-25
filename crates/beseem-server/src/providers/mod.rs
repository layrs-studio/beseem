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
use beseem_core::{Account, ProviderKind, ToolCallStatus};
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
    Failed(String),
}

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
}

pub trait ProviderAdapter: Send + Sync {
    fn kind(&self) -> ProviderKind;
    fn models(&self, account: &Account) -> Vec<ModelOption>;
    /// Starts the turn; events arrive on the receiver, which closes when the turn ends.
    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent>;
}

pub type Adapters = HashMap<ProviderKind, Arc<dyn ProviderAdapter>>;

/// Provider errors meaning the conversation to resume no longer exists.
pub fn is_lost_session(message: &str) -> bool {
    let re = regex::Regex::new(
        r"(?i)no conversation found|(session|thread|conversation)[^.]{0,40}(not found|does not exist|introuvable)|not found[^.]{0,20}(session|thread)",
    )
    .expect("valid regex");
    re.is_match(message)
}

pub fn friendly_error(provider: ProviderKind, raw: &str) -> String {
    let lower = raw.to_lowercase();
    let name = provider.display_name();
    if lower.contains("log in") || lower.contains("login") || lower.contains("authenticat") || lower.contains("401") || lower.contains("unauthorized") {
        return format!("Ce compte {name} n'est pas connecté. Reconnectez-le dans les réglages des comptes.");
    }
    if lower.contains("usage limit") || lower.contains("rate limit") || lower.contains("429") {
        return format!("La limite d'utilisation de ce compte {name} est atteinte. Réessayez plus tard ou changez de modèle.");
    }
    format!("{name} a rencontré une erreur : {}", raw.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_lost_sessions_only() {
        assert!(is_lost_session("No conversation found with session ID: abc"));
        assert!(is_lost_session("thread 019a not found"));
        assert!(!is_lost_session("La limite d'utilisation de ce compte Claude est atteinte."));
        assert!(!is_lost_session("Ce compte Claude n'est pas connecté."));
    }
}
