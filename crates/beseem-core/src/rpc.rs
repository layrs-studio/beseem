//! Payloads of the JSON-RPC socket between the web app and the server.

use crate::entities::{Account, Item, ProviderKind, Run, RunStatus, View, ViewVersionInfo, Workspace};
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
    /// Logins to websites (records only: secrets never leave the server).
    pub logins: Vec<crate::logins::SiteLogin>,
    pub connectors: Vec<crate::connectors::Connector>,
    /// Workspace sources (their data is read apart).
    pub sources: Vec<crate::sources::Source>,
    /// Connector calls waiting for the user's confirmation.
    pub pending_confirmations: Vec<crate::connectors::ConnectorConfirmation>,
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
    /// Recent runs of the conversation (task runs excluded).
    pub runs: Vec<Run>,
    /// The latest run of each task.
    pub task_runs: Vec<Run>,
}

/// Answer to `tasks.run` and `actions.call`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CallReply {
    /// The task run, when one was queued or joined.
    pub run_id: Option<String>,
    /// Its status when the reply was sent: still `running` after the wait limit.
    pub status: Option<RunStatus>,
    #[ts(type = "unknown")]
    pub value: serde_json::Value,
    /// Why it failed or was refused.
    pub error: Option<Message>,
}

impl CallReply {
    pub fn value(value: serde_json::Value) -> Self {
        Self { run_id: None, status: None, value, error: None }
    }

    pub fn refused(error: Message) -> Self {
        Self { run_id: None, status: None, value: serde_json::Value::Null, error: Some(error) }
    }
}

/// A task run of a view as its canvas sees it (`beseem.tasks.active()`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TaskRunInfo {
    pub run_id: String,
    pub task_id: Option<String>,
    pub status: RunStatus,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// For a run started by connector events: how many items its `events` input holds.
    pub items: Option<u32>,
    /// What a running run is doing, from its tool calls (kept in memory by the server
    /// while it runs; null once it ended or when unknown).
    pub activity: Option<RunActivity>,
}

/// What a task run is doing, counted by the server from its tool calls (not from what
/// the AI reports).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunActivity {
    /// The tool call running now, else the last one.
    pub current: Option<RunStep>,
    /// Tool calls finished so far.
    pub calls: u32,
    /// Connector actions that search (`mail_search`, `gmail_search`…).
    pub searches: u32,
    /// Items read by connector actions that read (`mail_read`, `gmail_read`…).
    pub reads: u32,
    /// memory_ingest calls waiting for the memory, and those answered.
    pub ingests_pending: u32,
    pub ingests_done: u32,
    /// Values the run wrote to the view's store.
    pub store_writes: u32,
    /// When its first tool call started.
    pub since: String,
}

/// One tool call of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunStep {
    pub tool: String,
    /// For connector_run: the action id (`mail_search`, `gmail_read`…).
    pub action: Option<String>,
    /// For connector_run: the connector's name.
    pub connector: Option<String>,
    pub started_at: String,
    /// False once it returned (the run is then thinking before its next call).
    pub running: bool,
}

/// A task run's activity changed (pushed at most about once a second per run).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunActivityUpdate {
    pub view_id: String,
    pub run_id: String,
    pub activity: RunActivity,
}

/// What a running consolidation is doing, from its tool calls (kept in memory by the
/// server while it runs, not in the event log; pushed at most about once a second).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConsolidationActivity {
    pub consolidation_id: String,
    pub workspace_id: String,
    /// The step (model turn) it is at, from 1, and the most it may take.
    pub turn: u32,
    pub max_turns: u32,
    pub turn_started_at: String,
    /// Since when no tool call runs (it waits for the model); null while one runs.
    pub idle_since: Option<String>,
    /// Its last tool calls, newest first, those running included (a few at most).
    pub recent: Vec<ConsolidationAction>,
    /// Tool calls made so far, and what those that succeeded did.
    pub calls: u32,
    /// Nodes opened (memory_get, memory_tree with ids).
    pub reads: u32,
    /// Nodes created or changed (merges: the node that stays).
    pub writes: u32,
    /// Nodes folded into another.
    pub merged: u32,
    /// memory_search calls.
    pub searches: u32,
    /// Reads at the source: connections and scheduled sources.
    pub checks: u32,
    /// When it started.
    pub since: String,
}

/// One tool call of a consolidation, as structured data the page words.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConsolidationAction {
    /// Its number in the consolidation.
    pub id: u32,
    pub tool: String,
    /// memory_search: its keywords.
    pub keywords: Vec<String>,
    /// Titles of the nodes it names (a few at most), or the lexicon entry, the source.
    pub titles: Vec<String>,
    /// How many nodes it names (memory_write: the nodes it changes; merge: those folded).
    pub count: u32,
    /// memory_write: the operation of all its changes, or "mixed".
    pub op: Option<String>,
    /// memory_write merge: the title of the node that stays.
    pub target: Option<String>,
    /// connector_run: the connector's name and the action id.
    pub connector: Option<String>,
    pub action: Option<String>,
    pub started_at: String,
    /// Null while it runs.
    pub finished_at: Option<String>,
    pub failed: bool,
}

impl From<&Run> for TaskRunInfo {
    fn from(run: &Run) -> Self {
        let items = run
            .task_input
            .as_ref()
            .and_then(|input| input.get(crate::tasks::EVENTS_INPUT))
            .and_then(serde_json::Value::as_array)
            .map(|events| events.len() as u32);
        Self {
            run_id: run.id.clone(),
            task_id: run.task_id.clone(),
            status: run.status,
            created_at: run.created_at.clone(),
            started_at: run.started_at.clone(),
            finished_at: run.completed_at.clone(),
            items,
            activity: None,
        }
    }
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
    Event { envelope: Box<EventEnvelope> },
    Login { state: LoginState },
    Runtime { progress: RuntimeProgress },
    /// A task run's live activity (not in the event log).
    Activity { update: RunActivityUpdate },
    /// A running consolidation's live activity (not in the event log).
    ConsolidationActivity { activity: ConsolidationActivity },
}
