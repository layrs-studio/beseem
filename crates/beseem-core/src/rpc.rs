//! Payloads of the JSON-RPC socket between the web app and the server.

use crate::entities::{Account, Item, ProviderKind, Run, View, ViewVersionInfo, Workspace};
use crate::events::EventEnvelope;
use crate::Message;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ShellSnapshot {
    /// Last event sequence included; subscribe after it.
    #[ts(type = "number")]
    pub sequence: u64,
    pub workspaces: Vec<Workspace>,
    pub views: Vec<View>,
    pub accounts: Vec<Account>,
    /// Runs that are queued or running.
    pub active_runs: Vec<Run>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewSnapshot {
    #[ts(type = "number")]
    pub sequence: u64,
    pub view: View,
    pub versions: Vec<ViewVersionInfo>,
    /// HTML of the current version, or None when nothing is built yet.
    pub current_html: Option<String>,
    pub items: Vec<Item>,
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModelOption {
    /// Provider model id; empty = the provider's default model.
    pub id: String,
    pub label: Message,
    pub hint: Option<Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LoginStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// A sign-in driven in the background by the provider's own CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LoginState {
    pub login_id: String,
    pub account_id: String,
    pub status: LoginStatus,
    /// Sign-in page to open, once the CLI printed it.
    pub url: Option<String>,
    /// The CLI waits for a code pasted by the user.
    pub awaiting_code: bool,
    /// Last lines of CLI output, for troubleshooting.
    pub output: Vec<String>,
    pub message: Option<Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RuntimePhase {
    Metadata,
    Downloading,
    Unpacking,
    Done,
    Failed,
}

/// Progress of a provider CLI being downloaded or updated by Beseem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RuntimeProgress {
    pub provider: ProviderKind,
    pub phase: RuntimePhase,
    pub percent: Option<u8>,
}

/// Messages pushed by the server.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ServerPush {
    Event { envelope: EventEnvelope },
    Login { state: LoginState },
    Runtime { progress: RuntimeProgress },
}
