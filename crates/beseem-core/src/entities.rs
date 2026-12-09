//! Entities. JSON shapes are part of the contract with the web app (camelCase fields,
//! snake_case enum values); TypeScript bindings are generated from these types.

use crate::tasks::{ActionLink, ViewAction, ViewTask};
use crate::Message;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ProviderKind {
    Claude,
    Codex,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 2] = [ProviderKind::Claude, ProviderKind::Codex];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Claude => "claude",
            ProviderKind::Codex => "codex",
        }
    }

    /// Name shown to users.
    pub fn display_name(self) -> &'static str {
        match self {
            ProviderKind::Claude => "Claude",
            ProviderKind::Codex => "ChatGPT",
        }
    }
}

/// Where an account's credentials live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AccountKind {
    /// The CLI's default home: the login already on this PC, shared with the terminal.
    System,
    /// An isolated home inside Beseem's data folder.
    Managed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AccountStatus {
    Unknown,
    Checking,
    Ready,
    NeedsLogin,
    MissingCli,
    Error,
}

/// An AI account. Belongs to the user and can be attributed to several workspaces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Account {
    pub id: String,
    pub provider: ProviderKind,
    pub kind: AccountKind,
    pub label: String,
    /// Config home (CLAUDE_CONFIG_DIR / CODEX_HOME). None = the CLI's default home.
    pub home_path: Option<String>,
    pub status: AccountStatus,
    pub status_detail: Option<Message>,
    pub email: Option<String>,
    /// Subscription as reported by the CLI (`max`, `pro`, `chatgpt`, `api_key`…).
    pub plan: Option<String>,
    pub cli_version: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ModelSelection {
    pub account_id: String,
    /// Provider model id; empty = the provider's default model.
    pub model: String,
}

/// Groups views (and later sources and automations). The unit of isolation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    /// Accounts this workspace may use, attributed explicitly.
    pub account_ids: Vec<String>,
    pub default_model: Option<ModelSelection>,
    /// The model the memory's ingestion agent uses (none: the account's fast model).
    #[serde(default)]
    pub ingest_model: Option<ModelSelection>,
    /// The model the memory's consolidation uses (none: the account's balanced model).
    #[serde(default)]
    pub consolidation_model: Option<ModelSelection>,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
}

/// Where the view wants the prompt box: the view (the AI) picks among fixed anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PromptDock {
    Bottom,
    Right,
    Top,
    Collapsed,
}

impl PromptDock {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "bottom" => Some(Self::Bottom),
            "right" => Some(Self::Right),
            "top" => Some(Self::Top),
            "collapsed" => Some(Self::Collapsed),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Right => "right",
            Self::Top => "top",
            Self::Collapsed => "collapsed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewLayout {
    pub prompt_dock: PromptDock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ViewStatus {
    Idle,
    Queued,
    Running,
    Error,
}

/// A custom canvas born from a need, built and kept up to date by the AI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct View {
    pub id: String,
    pub workspace_id: String,
    pub title: String,
    /// The need the user typed when creating the view.
    pub need: String,
    /// Version shown. 0 = nothing built yet.
    pub current_version: u32,
    pub latest_version: u32,
    pub layout: ViewLayout,
    pub model_selection: Option<ModelSelection>,
    pub status: ViewStatus,
    /// Provider conversation id per account, so a view keeps its conversation across runs.
    #[ts(type = "Record<string, string>")]
    pub provider_sessions: std::collections::BTreeMap<String, String>,
    /// Background AI jobs of this view.
    #[serde(default)]
    pub tasks: Vec<ViewTask>,
    /// Actions this view exposes to the other views of its workspace.
    #[serde(default)]
    pub actions: Vec<ViewAction>,
    /// Actions of other views this view uses.
    #[serde(default)]
    pub uses: Vec<ActionLink>,
    /// Which connections of the workspace this view may use (default: all of them).
    #[serde(default)]
    pub connector_access: crate::connectors::ConnectorAccess,
    /// Example entries a preset put in the store until real data arrives. Cleared (those
    /// still untouched) once a connection feeding the view is reachable or one of its
    /// tasks completes.
    #[serde(default)]
    pub demo_data: Option<DemoData>,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
}

/// The example entries of an imported preset, kept until real data replaces them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DemoData {
    pub keys: Vec<String>,
    /// When they were written: an entry updated since then holds real data and is kept.
    pub written_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum VersionAuthor {
    Ai,
    User,
    System,
}

impl VersionAuthor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ai => "ai",
            Self::User => "user",
            Self::System => "system",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "ai" => Self::Ai,
            "user" => Self::User,
            _ => Self::System,
        }
    }
}

/// One immutable version of a view's canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewVersion {
    pub view_id: String,
    pub version: u32,
    /// Self-contained HTML document rendered in a sandboxed iframe.
    pub html: String,
    /// What changed, written by the AI in the user's language. Empty for restores.
    pub summary: String,
    /// Set when this version restores an earlier one.
    #[serde(default)]
    pub restored_from: Option<u32>,
    /// Displayed label `major.minor`; `version` stays the internal sequence.
    /// 0 on versions saved before labels existed: read them as `version.0`.
    #[serde(default)]
    pub major: u32,
    #[serde(default)]
    pub minor: u32,
    pub author: VersionAuthor,
    pub run_id: Option<String>,
    pub created_at: String,
}

/// Version metadata without the (potentially large) HTML.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewVersionInfo {
    pub view_id: String,
    pub version: u32,
    /// What changed, written by the AI in the user's language. Empty for restores.
    pub summary: String,
    /// Set when this version restores an earlier one.
    #[serde(default)]
    pub restored_from: Option<u32>,
    /// Displayed label `major.minor`; `version` stays the internal sequence.
    /// 0 on versions saved before labels existed: read them as `version.0`.
    #[serde(default)]
    pub major: u32,
    #[serde(default)]
    pub minor: u32,
    pub author: VersionAuthor,
    pub run_id: Option<String>,
    pub created_at: String,
}

/// How much a new version changes the view, as the builder judges it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionChange {
    /// A new layout, a new feature or a significant redesign.
    Major,
    /// Fixes, tweaks, wording, small additions.
    #[default]
    Minor,
}

/// `(major, minor)` of a stored version; versions saved before labels existed read as `version.0`.
pub fn version_label_parts(version: u32, major: u32, minor: u32) -> (u32, u32) {
    if major == 0 { (version, 0) } else { (major, minor) }
}

/// The label of the version following `previous` (`None` when the view has none yet: 1.0).
pub fn next_version_label(previous: Option<(u32, u32)>, change: VersionChange) -> (u32, u32) {
    match (previous, change) {
        (None, _) => (1, 0),
        (Some((major, _)), VersionChange::Major) => (major + 1, 0),
        (Some((major, minor)), VersionChange::Minor) => (major, minor + 1),
    }
}

impl ViewVersionInfo {
    pub fn label_parts(&self) -> (u32, u32) {
        version_label_parts(self.version, self.major, self.minor)
    }

    pub fn label(&self) -> String {
        let (major, minor) = self.label_parts();
        format!("{major}.{minor}")
    }
}

impl ViewVersion {
    pub fn label_parts(&self) -> (u32, u32) {
        version_label_parts(self.version, self.major, self.minor)
    }

    pub fn label(&self) -> String {
        let (major, minor) = self.label_parts();
        format!("{major}.{minor}")
    }

    pub fn info(&self) -> ViewVersionInfo {
        ViewVersionInfo {
            view_id: self.view_id.clone(),
            version: self.version,
            summary: self.summary.clone(),
            restored_from: self.restored_from,
            major: self.major,
            minor: self.minor,
            author: self.author,
            run_id: self.run_id.clone(),
            created_at: self.created_at.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunKind {
    User,
    Automation,
    System,
    /// A view task: runs in the background, outside the view's conversation.
    Task,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
}

impl Run {
    pub fn is_task(&self) -> bool {
        self.kind == RunKind::Task
    }
}

impl RunStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One AI turn on a view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Run {
    pub id: String,
    pub view_id: String,
    pub workspace_id: String,
    pub kind: RunKind,
    /// Reserved for future delegation; always None in v1.
    pub parent_run_id: Option<String>,
    pub status: RunStatus,
    pub prompt: String,
    pub model_selection: ModelSelection,
    pub error: Option<Message>,
    /// For task runs: the task and the input it was given.
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    #[ts(type = "unknown")]
    pub task_input: Option<serde_json::Value>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ItemKind {
    UserMessage,
    AssistantMessage,
    ToolCall,
    ViewChange,
    Error,
    /// The AI asks the user to connect to a website (`message` carries the login's id).
    LoginRequest,
    /// The AI asks the user to connect a service such as Google (`message` carries the
    /// provider and the products).
    ServiceRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ToolCallStatus {
    Running,
    Completed,
    Failed,
}

/// One entry of a view's conversation timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Item {
    pub id: String,
    pub view_id: String,
    pub run_id: String,
    pub kind: ItemKind,
    /// Words of the user or the AI.
    pub text: String,
    /// Text written by Beseem itself (errors, restores), translated by the web app.
    #[serde(default)]
    pub message: Option<Message>,
    pub tool_name: Option<String>,
    pub tool_status: Option<ToolCallStatus>,
    /// For view_change items: the version created.
    pub version: Option<u32>,
    /// Still being streamed.
    pub streaming: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// A value in a view's own store, read by the canvas through `window.beseem.store`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StoreEntry {
    pub key: String,
    #[ts(type = "unknown")]
    pub value: serde_json::Value,
    pub updated_at: String,
}
