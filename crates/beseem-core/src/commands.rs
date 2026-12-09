//! Commands sent by clients. Every command carries a client-chosen `commandId`:
//! dispatching the same id twice replays the first result. Ids of entities created
//! by a command are chosen by the client too, so a retry never creates a duplicate.

use crate::catalog::ViewExport;
use crate::entities::ModelSelection;
use crate::memory_graph::{EdgeKind, EdgeStatus, EntityKind};
use crate::tasks::{ActionDefinition, Author, TaskDefinition};
use crate::{Message, Rejection};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceCreate {
    pub command_id: String,
    pub workspace_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceRename {
    pub command_id: String,
    pub workspace_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceArchive {
    pub command_id: String,
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceSetAccounts {
    pub command_id: String,
    pub workspace_id: String,
    pub account_ids: Vec<String>,
    pub default_model: Option<ModelSelection>,
}

/// The models the workspace's memory work uses: the ingestion agent's and the
/// consolidation's. None: the default (the fast model, the balanced model).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceSetMemoryModels {
    pub command_id: String,
    pub workspace_id: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub ingest_model: Option<ModelSelection>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub consolidation_model: Option<ModelSelection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewCreate {
    pub command_id: String,
    pub view_id: String,
    /// Id of the first run (building the view).
    pub run_id: String,
    pub workspace_id: String,
    pub need: String,
    /// Defaults to the workspace's default model.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub model_selection: Option<ModelSelection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewRename {
    pub command_id: String,
    pub view_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewArchive {
    pub command_id: String,
    pub view_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewSetModel {
    pub command_id: String,
    pub view_id: String,
    pub model_selection: ModelSelection,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewSendMessage {
    pub command_id: String,
    pub view_id: String,
    pub run_id: String,
    pub text: String,
    /// Overrides the view's model for this run and becomes the view's model.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub model_selection: Option<ModelSelection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewRestoreVersion {
    pub command_id: String,
    pub view_id: String,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunInterrupt {
    pub command_id: String,
    pub run_id: String,
}

/// Creates or replaces a task of a view (by its id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewTaskSave {
    pub command_id: String,
    pub view_id: String,
    pub task: TaskDefinition,
    pub author: Author,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewTaskRemove {
    pub command_id: String,
    pub view_id: String,
    pub task_id: String,
}

/// Queues a run of a task, outside the view's conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewTaskRun {
    pub command_id: String,
    pub view_id: String,
    pub task_id: String,
    pub run_id: String,
    #[serde(default)]
    #[ts(type = "unknown", optional)]
    pub input: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewActionSave {
    pub command_id: String,
    pub view_id: String,
    pub action: ActionDefinition,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewActionRemove {
    pub command_id: String,
    pub view_id: String,
    pub action_id: String,
    /// Removes it even if other views use it.
    #[serde(default)]
    #[ts(optional)]
    pub force: Option<bool>,
}

/// Declares that a view uses an action of another view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewLinkAdd {
    pub command_id: String,
    pub view_id: String,
    pub target_view_id: String,
    pub action_id: String,
}

/// The user allows (or stops allowing) a view to run another view's action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewLinkApprove {
    pub command_id: String,
    pub view_id: String,
    pub target_view_id: String,
    pub action_id: String,
    pub approved: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewLinkRemove {
    pub command_id: String,
    pub view_id: String,
    pub target_view_id: String,
    pub action_id: String,
}

/// The user chooses which connections of the workspace a view may use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewConnectionsSet {
    pub command_id: String,
    pub view_id: String,
    pub access: crate::connectors::ConnectorAccess,
}

/// Creates a view from an exported file or a preset of the catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewImport {
    pub command_id: String,
    pub view_id: String,
    pub workspace_id: String,
    pub export: ViewExport,
    /// Also restore the data saved with the view, if the file has it.
    pub with_data: bool,
}

/// The user writes or edits a fact of the workspace's profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryFactSave {
    pub command_id: String,
    pub workspace_id: String,
    pub node_id: String,
    pub text: String,
}

/// The user writes or edits an entry of the lexicon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryEntitySave {
    pub command_id: String,
    pub workspace_id: String,
    pub node_id: String,
    pub name: String,
    pub entity_kind: EntityKind,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub note: String,
}

/// The user rewrites a node of the tree (recorded in its history).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryNodeEdit {
    pub command_id: String,
    pub workspace_id: String,
    pub node_id: String,
    pub title: String,
    pub short: String,
    /// The detailed description.
    #[serde(default)]
    pub body: String,
}

/// The user folds nodes of the tree into another (recorded in their histories; the
/// merged nodes are deleted "merged into" it, so restoring one undoes the merge).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryNodeMerge {
    pub command_id: String,
    pub workspace_id: String,
    /// The node that stays.
    pub node_id: String,
    /// The nodes folded into it.
    pub merged_ids: Vec<String>,
    pub title: String,
    pub short: String,
    #[serde(default)]
    pub body: String,
}

/// Forgets a fact or an entity, with its links; a node of the tree is deleted (hidden,
/// with its children) and kept in its history until the next consolidation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryNodeRemove {
    pub command_id: String,
    pub workspace_id: String,
    pub node_id: String,
}

/// Accepts (active) or refuses (rejected, never proposed again) a link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryEdgeSet {
    pub command_id: String,
    pub workspace_id: String,
    pub edge_id: String,
    pub status: EdgeStatus,
}

/// The user links two elements.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryEdgeAdd {
    pub command_id: String,
    pub workspace_id: String,
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
}

/// Empties a workspace's memory tree, with its pending ingestions; the profile and
/// the lexicon only when asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryClear {
    pub command_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub profile: bool,
    #[serde(default)]
    pub lexicon: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type")]
#[ts(export)]
pub enum Command {
    #[serde(rename = "workspace.create")]
    WorkspaceCreate(WorkspaceCreate),
    #[serde(rename = "workspace.rename")]
    WorkspaceRename(WorkspaceRename),
    #[serde(rename = "workspace.archive")]
    WorkspaceArchive(WorkspaceArchive),
    #[serde(rename = "workspace.setAccounts")]
    WorkspaceSetAccounts(WorkspaceSetAccounts),
    #[serde(rename = "workspace.setMemoryModels")]
    WorkspaceSetMemoryModels(WorkspaceSetMemoryModels),
    #[serde(rename = "view.create")]
    ViewCreate(ViewCreate),
    #[serde(rename = "view.rename")]
    ViewRename(ViewRename),
    #[serde(rename = "view.archive")]
    ViewArchive(ViewArchive),
    #[serde(rename = "view.setModel")]
    ViewSetModel(ViewSetModel),
    #[serde(rename = "view.sendMessage")]
    ViewSendMessage(ViewSendMessage),
    #[serde(rename = "view.restoreVersion")]
    ViewRestoreVersion(ViewRestoreVersion),
    #[serde(rename = "view.import")]
    ViewImport(ViewImport),
    #[serde(rename = "view.task.save")]
    ViewTaskSave(ViewTaskSave),
    #[serde(rename = "view.task.remove")]
    ViewTaskRemove(ViewTaskRemove),
    #[serde(rename = "view.task.run")]
    ViewTaskRun(ViewTaskRun),
    #[serde(rename = "view.action.save")]
    ViewActionSave(ViewActionSave),
    #[serde(rename = "view.action.remove")]
    ViewActionRemove(ViewActionRemove),
    #[serde(rename = "view.link.add")]
    ViewLinkAdd(ViewLinkAdd),
    #[serde(rename = "view.link.approve")]
    ViewLinkApprove(ViewLinkApprove),
    #[serde(rename = "view.link.remove")]
    ViewLinkRemove(ViewLinkRemove),
    #[serde(rename = "view.connections.set")]
    ViewConnectionsSet(ViewConnectionsSet),
    #[serde(rename = "memory.fact.save")]
    MemoryFactSave(MemoryFactSave),
    #[serde(rename = "memory.entity.save")]
    MemoryEntitySave(MemoryEntitySave),
    #[serde(rename = "memory.node.edit")]
    MemoryNodeEdit(MemoryNodeEdit),
    #[serde(rename = "memory.node.merge")]
    MemoryNodeMerge(MemoryNodeMerge),
    #[serde(rename = "memory.node.remove")]
    MemoryNodeRemove(MemoryNodeRemove),
    #[serde(rename = "memory.edge.set")]
    MemoryEdgeSet(MemoryEdgeSet),
    #[serde(rename = "memory.edge.add")]
    MemoryEdgeAdd(MemoryEdgeAdd),
    #[serde(rename = "memory.clear")]
    MemoryClear(MemoryClear),
    #[serde(rename = "run.interrupt")]
    RunInterrupt(RunInterrupt),
}

/// Result of a dispatch, recorded as the command's receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CommandResult {
    pub command_id: String,
    pub ok: bool,
    /// Machine-readable reason when ok = false.
    pub code: Option<String>,
    pub message: Option<Message>,
    /// True when replayed from an earlier dispatch of the same commandId.
    pub replayed: bool,
}

impl CommandResult {
    pub fn ok(command_id: &str) -> Self {
        Self { command_id: command_id.into(), ok: true, code: None, message: None, replayed: false }
    }

    pub fn rejected(command_id: &str, rejection: &Rejection) -> Self {
        Self {
            command_id: command_id.into(),
            ok: false,
            code: Some(rejection.code.clone()),
            message: Some(rejection.message.clone()),
            replayed: false,
        }
    }
}

/// Ids end up in file paths (view folders, account homes): letters, digits, `-` and `_` only.
pub fn is_valid_id(value: &str) -> bool {
    (1..=100).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn id(value: &str, field: &str) -> Result<(), Rejection> {
    if !is_valid_id(value) {
        return Err(Rejection::invalid(Message::new("rejection.invalid_id").with("field", field)));
    }
    Ok(())
}

fn text(value: &mut String, field: &str, max_chars: usize) -> Result<(), Rejection> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(Rejection::invalid(Message::new("rejection.empty_field").with("field", field)));
    }
    if trimmed.chars().count() > max_chars {
        return Err(Rejection::invalid(Message::new("rejection.field_too_long").with("field", field).with("max", max_chars)));
    }
    *value = trimmed.to_string();
    Ok(())
}

impl Command {
    pub fn command_id(&self) -> &str {
        match self {
            Command::WorkspaceCreate(c) => &c.command_id,
            Command::WorkspaceRename(c) => &c.command_id,
            Command::WorkspaceArchive(c) => &c.command_id,
            Command::WorkspaceSetAccounts(c) => &c.command_id,
            Command::WorkspaceSetMemoryModels(c) => &c.command_id,
            Command::ViewCreate(c) => &c.command_id,
            Command::ViewRename(c) => &c.command_id,
            Command::ViewArchive(c) => &c.command_id,
            Command::ViewSetModel(c) => &c.command_id,
            Command::ViewSendMessage(c) => &c.command_id,
            Command::ViewRestoreVersion(c) => &c.command_id,
            Command::ViewImport(c) => &c.command_id,
            Command::ViewTaskSave(c) => &c.command_id,
            Command::ViewTaskRemove(c) => &c.command_id,
            Command::ViewTaskRun(c) => &c.command_id,
            Command::ViewActionSave(c) => &c.command_id,
            Command::ViewActionRemove(c) => &c.command_id,
            Command::ViewLinkAdd(c) => &c.command_id,
            Command::ViewLinkApprove(c) => &c.command_id,
            Command::ViewLinkRemove(c) => &c.command_id,
            Command::ViewConnectionsSet(c) => &c.command_id,
            Command::MemoryFactSave(c) => &c.command_id,
            Command::MemoryEntitySave(c) => &c.command_id,
            Command::MemoryNodeEdit(c) => &c.command_id,
            Command::MemoryNodeMerge(c) => &c.command_id,
            Command::MemoryNodeRemove(c) => &c.command_id,
            Command::MemoryEdgeSet(c) => &c.command_id,
            Command::MemoryEdgeAdd(c) => &c.command_id,
            Command::MemoryClear(c) => &c.command_id,
            Command::RunInterrupt(c) => &c.command_id,
        }
    }

    /// Checks field sizes and trims text fields.
    pub fn normalize(mut self) -> Result<Self, Rejection> {
        id(self.command_id(), "commandId")?;
        match &mut self {
            Command::WorkspaceCreate(c) => {
                id(&c.workspace_id, "workspaceId")?;
                text(&mut c.name, "name", 80)?;
            }
            Command::WorkspaceRename(c) => {
                id(&c.workspace_id, "workspaceId")?;
                text(&mut c.name, "name", 80)?;
            }
            Command::WorkspaceArchive(c) => id(&c.workspace_id, "workspaceId")?,
            Command::WorkspaceSetAccounts(c) => {
                id(&c.workspace_id, "workspaceId")?;
                for a in &c.account_ids {
                    id(a, "accountIds")?;
                }
            }
            Command::WorkspaceSetMemoryModels(c) => {
                id(&c.workspace_id, "workspaceId")?;
                for m in c.ingest_model.iter().chain(c.consolidation_model.iter()) {
                    id(&m.account_id, "accountId")?;
                }
            }
            Command::ViewCreate(c) => {
                id(&c.view_id, "viewId")?;
                id(&c.run_id, "runId")?;
                id(&c.workspace_id, "workspaceId")?;
                text(&mut c.need, "need", 4000)?;
            }
            Command::ViewRename(c) => {
                id(&c.view_id, "viewId")?;
                text(&mut c.title, "title", 120)?;
            }
            Command::ViewArchive(c) => id(&c.view_id, "viewId")?,
            Command::ViewSetModel(c) => id(&c.view_id, "viewId")?,
            Command::ViewSendMessage(c) => {
                id(&c.view_id, "viewId")?;
                id(&c.run_id, "runId")?;
                text(&mut c.text, "text", 20_000)?;
            }
            Command::ViewRestoreVersion(c) => {
                id(&c.view_id, "viewId")?;
                if c.version == 0 {
                    return Err(Rejection::invalid(Message::new("rejection.invalid_version")));
                }
            }
            Command::ViewImport(c) => {
                id(&c.view_id, "viewId")?;
                id(&c.workspace_id, "workspaceId")?;
            }
            Command::ViewTaskSave(c) => {
                id(&c.view_id, "viewId")?;
                c.task = c.task.clone().normalized()?;
            }
            Command::ViewTaskRemove(c) => {
                id(&c.view_id, "viewId")?;
                id(&c.task_id, "taskId")?;
            }
            Command::ViewTaskRun(c) => {
                id(&c.view_id, "viewId")?;
                id(&c.task_id, "taskId")?;
                id(&c.run_id, "runId")?;
                if c.input.as_ref().is_some_and(|i| i.to_string().len() > 100_000) {
                    return Err(Rejection::invalid(Message::new("rejection.invalid_input")));
                }
            }
            Command::ViewActionSave(c) => {
                id(&c.view_id, "viewId")?;
                c.action = c.action.clone().normalized()?;
            }
            Command::ViewActionRemove(c) => {
                id(&c.view_id, "viewId")?;
                id(&c.action_id, "actionId")?;
            }
            Command::ViewLinkAdd(ViewLinkAdd { view_id, target_view_id, action_id, .. })
            | Command::ViewLinkApprove(ViewLinkApprove { view_id, target_view_id, action_id, .. })
            | Command::ViewLinkRemove(ViewLinkRemove { view_id, target_view_id, action_id, .. }) => {
                id(view_id, "viewId")?;
                id(target_view_id, "targetViewId")?;
                id(action_id, "actionId")?;
            }
            Command::ViewConnectionsSet(c) => {
                id(&c.view_id, "viewId")?;
                if let crate::connectors::ConnectorAccess::Only { connector_ids } = &mut c.access {
                    for connector in connector_ids.iter() {
                        id(connector, "connectorIds")?;
                    }
                    let mut seen = std::collections::BTreeSet::new();
                    connector_ids.retain(|c| seen.insert(c.clone()));
                    if connector_ids.len() > crate::connectors::MAX_VIEW_CONNECTIONS {
                        return Err(Rejection::invalid(Message::new("rejection.too_many_connections").with("max", crate::connectors::MAX_VIEW_CONNECTIONS)));
                    }
                }
            }
            Command::MemoryFactSave(c) => {
                id(&c.workspace_id, "workspaceId")?;
                id(&c.node_id, "nodeId")?;
                text(&mut c.text, "text", 500)?;
            }
            Command::MemoryEntitySave(c) => {
                id(&c.workspace_id, "workspaceId")?;
                id(&c.node_id, "nodeId")?;
                text(&mut c.name, "name", 120)?;
                c.note = c.note.trim().chars().take(2000).collect();
                c.aliases = c.aliases.iter().map(|a| a.trim().chars().take(120).collect::<String>()).filter(|a| !a.is_empty()).take(30).collect();
            }
            Command::MemoryNodeEdit(c) => {
                id(&c.workspace_id, "workspaceId")?;
                id(&c.node_id, "nodeId")?;
                text(&mut c.title, "title", crate::memory_graph::MAX_TITLE_CHARS)?;
                text(&mut c.short, "short", crate::memory_graph::MAX_SHORT_CHARS)?;
                c.body = c.body.trim().to_string();
            }
            Command::MemoryNodeMerge(c) => {
                id(&c.workspace_id, "workspaceId")?;
                id(&c.node_id, "nodeId")?;
                if c.merged_ids.is_empty() || c.merged_ids.len() > 50 {
                    return Err(Rejection::invalid(Message::new("rejection.empty_field").with("field", "mergedIds")));
                }
                for m in &c.merged_ids {
                    id(m, "mergedIds")?;
                }
                text(&mut c.title, "title", crate::memory_graph::MAX_TITLE_CHARS)?;
                text(&mut c.short, "short", crate::memory_graph::MAX_SHORT_CHARS)?;
                c.body = c.body.trim().to_string();
            }
            Command::MemoryNodeRemove(c) => {
                id(&c.workspace_id, "workspaceId")?;
                id(&c.node_id, "nodeId")?;
            }
            Command::MemoryEdgeSet(c) => {
                id(&c.workspace_id, "workspaceId")?;
                id(&c.edge_id, "edgeId")?;
            }
            Command::MemoryEdgeAdd(c) => {
                id(&c.workspace_id, "workspaceId")?;
                id(&c.from, "from")?;
                id(&c.to, "to")?;
            }
            Command::MemoryClear(c) => id(&c.workspace_id, "workspaceId")?,
            Command::RunInterrupt(c) => id(&c.run_id, "runId")?,
        }
        Ok(self)
    }
}
