//! The decision step: from the current state and a command, compute the events,
//! the side effects to run after commit and the extra writes. No I/O here.

use crate::commands::*;
use crate::entities::*;
use crate::events::DomainEvent;
use crate::catalog::*;
use crate::memory_graph::*;
use crate::memory_tree::{TreeChange, TreeError, TreeTx};
use crate::tasks::*;
use crate::{Message, Rejection};
use serde_json::json;

/// Read access to the current state (projections).
pub trait ReadModel {
    fn workspace(&self, id: &str) -> Option<Workspace>;
    fn view(&self, id: &str) -> Option<View>;
    fn run(&self, id: &str) -> Option<Run>;
    fn account(&self, id: &str) -> Option<Account>;
    fn accounts(&self) -> Vec<Account>;
    fn active_runs(&self) -> Vec<Run>;
    fn version(&self, view_id: &str, version: u32) -> Option<ViewVersion>;
    fn views_in_workspace(&self, workspace_id: &str) -> Vec<View>;
    /// Task runs of a view created at or after `since` (an ISO prefix such as "2026-11-25").
    fn task_runs_since(&self, view_id: &str, since: &str) -> u32;
    fn memory_node(&self, id: &str) -> Option<MemoryNode>;
    fn memory_edge(&self, id: &str) -> Option<MemoryEdge>;
    /// Links from or to a node, whatever their status.
    fn memory_edges(&self, node_id: &str) -> Vec<MemoryEdge>;
    /// Tree nodes filed under `parent_id` (none: the top level), deleted ones included.
    fn memory_children(&self, workspace_id: &str, parent_id: Option<&str>) -> Vec<MemoryNode>;
    /// A connector (website or built-in connection), whatever its workspace.
    fn connector(&self, id: &str) -> Option<crate::connectors::Connector>;
    /// The connectors (website or built-in connections) of a workspace.
    fn connectors_in_workspace(&self, workspace_id: &str) -> Vec<crate::connectors::Connector>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    RunStart,
    /// File what was queued for a workspace's memory (the ingestion agent's turn).
    MemoryIngest,
    /// Consolidate a workspace's memory tree (on its own lane: filing goes on meanwhile).
    MemoryConsolidate,
}

impl EffectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EffectKind::RunStart => "run.start",
            EffectKind::MemoryIngest => "memory.ingest",
            EffectKind::MemoryConsolidate => "memory.consolidate",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "run.start" => Some(EffectKind::RunStart),
            "memory.ingest" => Some(EffectKind::MemoryIngest),
            "memory.consolidate" => Some(EffectKind::MemoryConsolidate),
            _ => None,
        }
    }
}

/// A side effect committed in the same transaction as the state that requires it
/// (transactional outbox), run after commit.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectRequest {
    /// Effects of one lane run one at a time, in order (one lane per view).
    pub lane: String,
    pub kind: EffectKind,
    pub payload: serde_json::Value,
    /// Enqueuing the same key twice is a no-op.
    pub dedupe_key: Option<String>,
}

/// Writes that are not events (bulky payloads), done in the same transaction.
#[derive(Debug, Clone, PartialEq)]
pub enum Write {
    InsertVersion(ViewVersion),
    SetStoreValue { view_id: String, key: String, value: serde_json::Value, at: String },
    DeleteStoreValue { view_id: String, key: String },
    /// Empties a view's store.
    ClearStore { view_id: String },
    /// Queues an ingestion request (its effect comes in the same commit).
    QueueIngest { id: String, workspace_id: String, request: IngestRequest, at: String },
    /// The ingestion agent starts working on these requests.
    StartIngestAttempt { ids: Vec<String>, at: String },
    /// Records how an ingestion ended.
    SettleIngest { id: String, status: String, error: Option<String>, at: String },
    /// One change of a tree node, kept until the next consolidation.
    RecordMemoryChange(MemoryChange),
    /// A consolidation succeeded: the history it reviewed (up to `through_seq`) is
    /// dropped, and its own changes are kept for display but no longer pending.
    SettleMemoryHistory { workspace_id: String, through_seq: i64 },
    /// The ingestion agent's conversation in a workspace (none: start a new one).
    SetMemorySession { workspace_id: String, session: Option<MemorySession> },
    /// Drops a workspace's pending ingestions and the agent's conversation.
    ClearMemoryWork { workspace_id: String },
    /// A new version of a connector's script.
    InsertConnectorVersion { connector_id: String, version: u32, script: String, author: String, at: String },
    /// A source's data, after a refresh that changed it.
    SetSourceData { workspace_id: String, source_id: String, data: serde_json::Value, at: String },
}

/// Out-of-band signals acted on after commit (no state of their own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    InterruptRun(String),
    /// A message sent while the view's AI is working: hand it to the running turn if
    /// its provider can take it (the run then settles when the provider confirms).
    SteerRun(String),
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Decision {
    pub events: Vec<DomainEvent>,
    pub effects: Vec<EffectRequest>,
    pub writes: Vec<Write>,
    pub signals: Vec<Signal>,
}

pub fn view_lane(view_id: &str) -> String {
    format!("view:{view_id}")
}

/// Task runs have their own lane: a running task never blocks the view's conversation.
pub fn task_lane(view_id: &str) -> String {
    format!("view-tasks:{view_id}")
}

/// The ingestion agent of a workspace works one batch at a time: no node is created twice.
pub fn memory_lane(workspace_id: &str) -> String {
    format!("memory:{workspace_id}")
}

/// The consolidation has its own lane: it lasts long, and what is handed to the memory
/// meanwhile (tasks wait for it) must still be filed. Writes are transactions, and what
/// the ingestion changes during a consolidation is left for the next one.
pub fn consolidation_lane(workspace_id: &str) -> String {
    format!("memory-consolidation:{workspace_id}")
}

pub fn run_start_key(run_id: &str) -> String {
    format!("run.start:{run_id}")
}

/// First line of the need, shortened to 60 characters.
pub fn title_from_need(need: &str) -> String {
    let first = need.lines().next().unwrap_or("").trim();
    if first.chars().count() <= 60 {
        first.to_string()
    } else {
        let cut: String = first.chars().take(57).collect();
        format!("{}…", cut.trim_end())
    }
}

fn reject<T>(code: &str) -> Result<T, Rejection> {
    Err(Rejection::new(code))
}

/// A rejection sharing its code with others but with its own message.
fn reject_as<T>(code: &str, key: &str) -> Result<T, Rejection> {
    Err(Rejection::with_message(code, Message::new(key)))
}

fn live_workspace(read: &impl ReadModel, id: &str) -> Result<Workspace, Rejection> {
    let Some(ws) = read.workspace(id) else { return reject("workspace_not_found") };
    if ws.archived_at.is_some() {
        return reject("workspace_archived");
    }
    Ok(ws)
}

fn live_view(read: &impl ReadModel, id: &str) -> Result<View, Rejection> {
    let Some(view) = read.view(id) else { return reject("view_not_found") };
    if view.archived_at.is_some() {
        return reject("view_archived");
    }
    Ok(view)
}

/// Picks the model for a run: explicit choice > the view's model > the workspace
/// default > the first attributed account. A remembered choice that is no longer
/// usable falls back silently; only an explicit choice is refused.
fn resolve_model(
    read: &impl ReadModel,
    ws: &Workspace,
    explicit: Option<&ModelSelection>,
    view_model: Option<&ModelSelection>,
) -> Result<ModelSelection, Rejection> {
    let usable = |m: &ModelSelection| ws.account_ids.contains(&m.account_id) && read.account(&m.account_id).is_some();
    let candidate = explicit
        .cloned()
        .or_else(|| view_model.filter(|m| usable(m)).cloned())
        .or_else(|| ws.default_model.as_ref().filter(|m| usable(m)).cloned())
        .or_else(|| ws.account_ids.first().map(|id| ModelSelection { account_id: id.clone(), model: String::new() }));
    let Some(candidate) = candidate else {
        return reject("no_account");
    };
    if !ws.account_ids.contains(&candidate.account_id) {
        return reject("account_not_in_workspace");
    }
    if read.account(&candidate.account_id).is_none() {
        return reject("account_not_found");
    }
    Ok(candidate)
}

fn queue_run(view: &View, run_id: &str, prompt: &str, model: ModelSelection, now: &str) -> (Vec<DomainEvent>, EffectRequest) {
    queue_run_as(view, run_id, RunKind::User, prompt, None, model, now)
}

/// A turn Beseem starts by itself in a view's conversation (to repair a connector, for
/// instance). The conversation shows `note` instead of the prompt, which is for the AI.
/// `model` replaces the view's model id (same account), e.g. BALANCED_MODEL.
pub fn queue_system_run(
    read: &impl ReadModel,
    view_id: &str,
    run_id: &str,
    prompt: &str,
    note: Message,
    model: Option<&str>,
    now: &str,
) -> Result<Decision, Rejection> {
    let view = live_view(read, view_id)?;
    let ws = live_workspace(read, &view.workspace_id)?;
    if read.run(run_id).is_some() {
        return reject_as("already_exists", "rejection.run_exists");
    }
    let mut resolved = resolve_model(read, &ws, None, view.model_selection.as_ref())?;
    if let Some(id) = model {
        resolved.model = id.to_string();
    }
    let (events, effect) = queue_run_as(&view, run_id, RunKind::System, prompt, Some(note), resolved, now);
    let status = if view.status == ViewStatus::Running { ViewStatus::Running } else { ViewStatus::Queued };
    let mut d = Decision::default();
    d.events.push(DomainEvent::ViewUpserted { view: View { status, updated_at: now.into(), ..view } });
    d.events.extend(events);
    d.effects.push(effect);
    Ok(d)
}

fn queue_run_as(
    view: &View,
    run_id: &str,
    kind: RunKind,
    prompt: &str,
    note: Option<Message>,
    model: ModelSelection,
    now: &str,
) -> (Vec<DomainEvent>, EffectRequest) {
    let run = Run {
        id: run_id.into(),
        view_id: view.id.clone(),
        workspace_id: view.workspace_id.clone(),
        kind,
        parent_run_id: None,
        status: RunStatus::Queued,
        prompt: prompt.into(),
        model_selection: model,
        error: None,
        task_id: None,
        task_input: None,
        created_at: now.into(),
        started_at: None,
        completed_at: None,
    };
    let item = Item {
        id: format!("{run_id}:prompt"),
        view_id: view.id.clone(),
        run_id: run_id.into(),
        kind: ItemKind::UserMessage,
        text: if note.is_some() { String::new() } else { prompt.into() },
        message: note,
        tool_name: None,
        tool_status: None,
        version: None,
        streaming: false,
        created_at: now.into(),
        updated_at: now.into(),
    };
    let effect = EffectRequest {
        lane: view_lane(&view.id),
        kind: EffectKind::RunStart,
        payload: json!({ "runId": run_id }),
        dedupe_key: Some(run_start_key(run_id)),
    };
    (vec![DomainEvent::RunUpserted { run }, DomainEvent::ItemUpserted { item }], effect)
}

/// The model of a task run. "Fast" keeps the view's account and asks for its fast model.
fn task_model(read: &impl ReadModel, ws: &Workspace, view: &View, model: &TaskModel) -> Result<ModelSelection, Rejection> {
    match model {
        TaskModel::Fast => {
            let base = resolve_model(read, ws, None, view.model_selection.as_ref())?;
            Ok(ModelSelection { model: FAST_MODEL.into(), ..base })
        }
        TaskModel::View => resolve_model(read, ws, None, view.model_selection.as_ref()),
        TaskModel::Custom { selection } => resolve_model(read, ws, Some(selection), None),
    }
}

fn find_task<'a>(view: &'a View, task_id: &str) -> Result<&'a ViewTask, Rejection> {
    view.tasks.iter().find(|t| t.definition.id == task_id).ok_or_else(|| Rejection::new("task_not_found"))
}

fn upsert_view(d: &mut Decision, view: View, now: &str) {
    d.events.push(DomainEvent::ViewUpserted { view: View { updated_at: now.into(), ..view } });
}

/// A memory node of a live workspace.
fn memory_node(read: &impl ReadModel, workspace_id: &str, node_id: &str) -> Result<MemoryNode, Rejection> {
    live_workspace(read, workspace_id)?;
    read.memory_node(node_id).filter(|n| n.workspace_id == workspace_id).ok_or_else(|| Rejection::new("memory_not_found"))
}

fn user_edge(workspace_id: &str, from: &str, to: &str, kind: EdgeKind, now: &str) -> MemoryEdge {
    MemoryEdge {
        id: edge_id(from, kind, to),
        workspace_id: workspace_id.into(),
        from: from.into(),
        to: to.into(),
        kind,
        label: String::new(),
        confidence: 1.0,
        status: EdgeStatus::Active,
        created_by: MemoryAuthor::User,
        created_at: now.into(),
        updated_at: now.into(),
    }
}

/// A refused tree change, as a rejection for the user.
fn tree_rejection(error: TreeError) -> Rejection {
    match error.code {
        "memory_not_found" => Rejection::new("memory_not_found"),
        _ => Rejection::with_message("invalid_memory_change", Message::new("rejection.invalid_memory_change").with("detail", error.message)),
    }
}

pub fn new_node(workspace_id: &str, id: &str, kind: NodeKind, title: &str, now: &str) -> MemoryNode {
    MemoryNode {
        id: id.into(),
        workspace_id: workspace_id.into(),
        kind,
        title: title.into(),
        short: String::new(),
        body: String::new(),
        entity_kind: None,
        aliases: Vec::new(),
        parent_id: None,
        sources: Vec::new(),
        changes: 0,
        deleted_at: None,
        created_by: MemoryAuthor::User,
        created_at: now.into(),
        updated_at: now.into(),
    }
}

pub fn decide(read: &impl ReadModel, command: &Command, now: &str) -> Result<Decision, Rejection> {
    let mut d = Decision::default();
    match command {
        Command::WorkspaceCreate(c) => {
            if read.workspace(&c.workspace_id).is_some() {
                return reject_as("already_exists", "rejection.workspace_exists");
            }
            // New workspaces get every existing account; the user narrows it in the settings.
            let accounts = read.accounts();
            let ready = accounts.iter().find(|a| a.status == AccountStatus::Ready).or(accounts.first());
            d.events.push(DomainEvent::WorkspaceUpserted {
                workspace: Workspace {
                    id: c.workspace_id.clone(),
                    name: c.name.clone(),
                    account_ids: accounts.iter().map(|a| a.id.clone()).collect(),
                    default_model: ready.map(|a| ModelSelection { account_id: a.id.clone(), model: String::new() }),
                    ingest_model: None,
                    consolidation_model: None,
                    created_at: now.into(),
                    updated_at: now.into(),
                    archived_at: None,
                },
            });
        }
        Command::WorkspaceRename(c) => {
            let ws = live_workspace(read, &c.workspace_id)?;
            d.events.push(DomainEvent::WorkspaceUpserted {
                workspace: Workspace { name: c.name.clone(), updated_at: now.into(), ..ws },
            });
        }
        Command::WorkspaceArchive(c) => {
            let ws = live_workspace(read, &c.workspace_id)?;
            d.events.push(DomainEvent::WorkspaceUpserted {
                workspace: Workspace { archived_at: Some(now.into()), updated_at: now.into(), ..ws },
            });
        }
        Command::WorkspaceSetAccounts(c) => {
            let ws = live_workspace(read, &c.workspace_id)?;
            let mut ids: Vec<String> = Vec::new();
            for id in &c.account_ids {
                if read.account(id).is_none() {
                    return reject("account_not_found");
                }
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            if let Some(m) = &c.default_model {
                if !ids.contains(&m.account_id) {
                    return reject_as("account_not_in_workspace", "rejection.default_model_not_attributed");
                }
            }
            let default_model = c
                .default_model
                .clone()
                .or_else(|| ids.first().map(|id| ModelSelection { account_id: id.clone(), model: String::new() }));
            d.events.push(DomainEvent::WorkspaceUpserted {
                workspace: Workspace { account_ids: ids, default_model, updated_at: now.into(), ..ws },
            });
        }
        Command::WorkspaceSetMemoryModels(c) => {
            let ws = live_workspace(read, &c.workspace_id)?;
            for m in c.ingest_model.iter().chain(c.consolidation_model.iter()) {
                if read.account(&m.account_id).is_none() {
                    return reject("account_not_found");
                }
                if !ws.account_ids.contains(&m.account_id) {
                    return reject("account_not_in_workspace");
                }
            }
            d.events.push(DomainEvent::WorkspaceUpserted {
                workspace: Workspace {
                    ingest_model: c.ingest_model.clone(),
                    consolidation_model: c.consolidation_model.clone(),
                    updated_at: now.into(),
                    ..ws
                },
            });
        }
        Command::ViewCreate(c) => {
            let ws = live_workspace(read, &c.workspace_id)?;
            if read.view(&c.view_id).is_some() {
                return reject_as("already_exists", "rejection.view_exists");
            }
            if read.run(&c.run_id).is_some() {
                return reject_as("already_exists", "rejection.run_exists");
            }
            let model = resolve_model(read, &ws, c.model_selection.as_ref(), None)?;
            let view = View {
                id: c.view_id.clone(),
                workspace_id: ws.id.clone(),
                title: title_from_need(&c.need),
                need: c.need.clone(),
                current_version: 0,
                latest_version: 0,
                layout: ViewLayout { prompt_dock: PromptDock::Bottom },
                model_selection: Some(model.clone()),
                status: ViewStatus::Queued,
                provider_sessions: Default::default(),
                tasks: Vec::new(),
                actions: Vec::new(),
                uses: Vec::new(),
                connector_access: Default::default(),
                demo_data: None,
                created_at: now.into(),
                updated_at: now.into(),
                archived_at: None,
            };
            let (events, effect) = queue_run(&view, &c.run_id, &c.need, model, now);
            d.events.push(DomainEvent::ViewUpserted { view });
            d.events.extend(events);
            d.effects.push(effect);
        }
        Command::ViewRename(c) => {
            let view = live_view(read, &c.view_id)?;
            d.events.push(DomainEvent::ViewUpserted { view: View { title: c.title.clone(), updated_at: now.into(), ..view } });
        }
        Command::ViewArchive(c) => {
            let view = live_view(read, &c.view_id)?;
            d.signals = read
                .active_runs()
                .into_iter()
                .filter(|r| r.view_id == view.id)
                .map(|r| Signal::InterruptRun(r.id))
                .collect();
            // Deleted for the user: its data goes, its tasks and listeners stop (they skip archived views).
            d.writes.push(Write::ClearStore { view_id: view.id.clone() });
            d.events.push(DomainEvent::ViewUpserted {
                view: View { archived_at: Some(now.into()), demo_data: None, updated_at: now.into(), ..view },
            });
        }
        Command::ViewSetModel(c) => {
            let view = live_view(read, &c.view_id)?;
            let ws = live_workspace(read, &view.workspace_id)?;
            let model = resolve_model(read, &ws, Some(&c.model_selection), None)?;
            d.events.push(DomainEvent::ViewUpserted {
                view: View { model_selection: Some(model), updated_at: now.into(), ..view },
            });
        }
        Command::ViewSendMessage(c) => {
            let view = live_view(read, &c.view_id)?;
            let ws = live_workspace(read, &view.workspace_id)?;
            if read.run(&c.run_id).is_some() {
                return reject_as("already_exists", "rejection.run_exists");
            }
            let model = resolve_model(read, &ws, c.model_selection.as_ref(), view.model_selection.as_ref())?;
            let (events, effect) = queue_run(&view, &c.run_id, &c.text, model.clone(), now);
            if view.status == ViewStatus::Running {
                d.signals.push(Signal::SteerRun(c.run_id.clone()));
            }
            let status = if view.status == ViewStatus::Running { ViewStatus::Running } else { ViewStatus::Queued };
            d.events.push(DomainEvent::ViewUpserted {
                view: View { model_selection: Some(model), status, updated_at: now.into(), ..view },
            });
            d.events.extend(events);
            d.effects.push(effect);
        }
        Command::ViewRestoreVersion(c) => {
            let view = live_view(read, &c.view_id)?;
            let Some(source) = read.version(&view.id, c.version) else {
                return reject("version_not_found");
            };
            if c.version == view.current_version {
                return reject("already_current");
            }
            let version = view.latest_version + 1;
            let source_label = source.label();
            // A restore is a minor step from the latest version: labels only go forward,
            // and `restored_from` already says which version came back.
            let previous = read.version(&view.id, view.latest_version).map(|v| v.label_parts());
            let (major, minor) = next_version_label(previous, VersionChange::Minor);
            let restored = ViewVersion {
                view_id: view.id.clone(),
                version,
                html: source.html,
                summary: String::new(),
                restored_from: Some(c.version),
                major,
                minor,
                author: VersionAuthor::User,
                run_id: None,
                created_at: now.into(),
            };
            let item = Item {
                id: format!("{}:restore", c.command_id),
                view_id: view.id.clone(),
                run_id: String::new(),
                kind: ItemKind::ViewChange,
                text: String::new(),
                message: Some(Message::new("version.restored").with("version", source_label)),
                tool_name: None,
                tool_status: None,
                version: Some(version),
                streaming: false,
                created_at: now.into(),
                updated_at: now.into(),
            };
            d.events.push(DomainEvent::ViewVersionAdded { version: restored.info() });
            d.events.push(DomainEvent::ViewUpserted {
                view: View { current_version: version, latest_version: version, updated_at: now.into(), ..view },
            });
            d.events.push(DomainEvent::ItemUpserted { item });
            d.writes.push(Write::InsertVersion(restored));
        }
        Command::RunInterrupt(c) => {
            let Some(run) = read.run(&c.run_id) else { return reject("run_not_found") };
            match run.status {
                RunStatus::Queued => {
                    // Task runs never change the view's status.
                    let still_queued =
                        run.is_task() || read.active_runs().iter().any(|r| r.view_id == run.view_id && r.id != run.id && !r.is_task());
                    if let (Some(view), false) = (read.view(&run.view_id), still_queued) {
                        d.events.push(DomainEvent::ViewUpserted {
                            view: View { status: ViewStatus::Idle, updated_at: now.into(), ..view },
                        });
                    }
                    d.events.insert(
                        0,
                        DomainEvent::RunUpserted {
                            run: Run { status: RunStatus::Cancelled, completed_at: Some(now.into()), ..run },
                        },
                    );
                }
                RunStatus::Running => d.signals.push(Signal::InterruptRun(run.id)),
                _ => return reject("run_finished"),
            }
        }
        Command::ViewImport(c) => {
            let ws = live_workspace(read, &c.workspace_id)?;
            if read.view(&c.view_id).is_some() {
                return reject_as("already_exists", "rejection.view_exists");
            }
            let export = &c.export;
            if export.format != VIEW_EXPORT_FORMAT || export.version == 0 || export.version > VIEW_EXPORT_VERSION {
                return reject("unsupported_export");
            }
            let source = &export.view;
            let title: String = source.title.trim().chars().take(120).collect();
            if title.is_empty() || source.html.trim().is_empty() || source.html.len() > MAX_IMPORT_HTML_BYTES {
                return reject("invalid_export");
            }
            // Accounts chosen on another PC mean nothing here: those tasks use the fast model.
            let mut tasks = Vec::new();
            for task in source.tasks.iter().take(MAX_TASKS_PER_VIEW) {
                let mut definition = task.clone().normalized().map_err(|_| Rejection::new("invalid_export"))?;
                if matches!(definition.model, TaskModel::Custom { .. }) {
                    definition.model = TaskModel::Fast;
                }
                tasks.push(ViewTask { definition, updated_by: Author::User, updated_at: now.into() });
            }
            let task_exists = |id: &str| tasks.iter().any(|t| t.definition.id == id);
            let mut actions = Vec::new();
            for action in source.actions.iter().take(MAX_ACTIONS_PER_VIEW) {
                let definition = action.clone().normalized().map_err(|_| Rejection::new("invalid_export"))?;
                if let ActionImpl::Task { task_id } = &definition.implementation {
                    if !task_exists(task_id) {
                        continue;
                    }
                }
                actions.push(ViewAction { definition, updated_at: now.into() });
            }
            let model_selection = resolve_model(read, &ws, None, None).ok();
            let need: String = source.need.trim().chars().take(4000).collect();
            let version = ViewVersion {
                view_id: c.view_id.clone(),
                version: 1,
                html: source.html.clone(),
                summary: String::new(),
                restored_from: None,
                major: 1,
                minor: 0,
                author: VersionAuthor::System,
                run_id: None,
                created_at: now.into(),
            };
            let mut view = View {
                id: c.view_id.clone(),
                workspace_id: ws.id.clone(),
                title: title.clone(),
                need: if need.is_empty() { title } else { need },
                current_version: 1,
                latest_version: 1,
                layout: source.layout.clone(),
                model_selection,
                status: ViewStatus::Idle,
                provider_sessions: Default::default(),
                tasks,
                actions,
                uses: Vec::new(),
                connector_access: Default::default(),
                demo_data: None,
                created_at: now.into(),
                updated_at: now.into(),
                archived_at: None,
            };
            if c.with_data {
                if let Some(entries) = &export.store {
                    if entries.len() > MAX_IMPORT_ENTRIES {
                        return reject("invalid_export");
                    }
                    // Example data only until real data comes: none if a connection already feeds the view.
                    let fed = entries.iter().any(ExportedEntry::is_demo)
                        && read.connectors_in_workspace(&ws.id).iter().any(|k| crate::connectors::feeds_view(&view, k));
                    let mut demo_keys = Vec::new();
                    for entry in entries {
                        if entry.key.is_empty() || entry.key.len() > 200 || entry.value.to_string().len() > MAX_IMPORT_VALUE_BYTES {
                            return reject("invalid_export");
                        }
                        if entry.is_demo() {
                            if fed {
                                continue;
                            }
                            demo_keys.push(entry.key.clone());
                        }
                        d.writes.push(Write::SetStoreValue { view_id: c.view_id.clone(), key: entry.key.clone(), value: entry.value.clone(), at: now.into() });
                    }
                    if !demo_keys.is_empty() {
                        view.demo_data = Some(DemoData { keys: demo_keys, written_at: now.into() });
                    }
                }
            }
            d.events.push(DomainEvent::ViewUpserted { view });
            d.events.push(DomainEvent::ViewVersionAdded { version: version.info() });
            d.events.push(DomainEvent::ItemUpserted {
                item: Item {
                    id: format!("{}:import", c.command_id),
                    view_id: c.view_id.clone(),
                    run_id: String::new(),
                    kind: ItemKind::ViewChange,
                    text: String::new(),
                    message: Some(Message::new("version.imported")),
                    tool_name: None,
                    tool_status: None,
                    version: Some(1),
                    streaming: false,
                    created_at: now.into(),
                    updated_at: now.into(),
                },
            });
            d.writes.push(Write::InsertVersion(version));
        }
        Command::ViewTaskSave(c) => {
            let view = live_view(read, &c.view_id)?;
            let ws = live_workspace(read, &view.workspace_id)?;
            if let TaskModel::Custom { selection } = &c.task.model {
                resolve_model(read, &ws, Some(selection), None)?;
            }
            let entry = ViewTask { definition: c.task.clone(), updated_by: c.author, updated_at: now.into() };
            let mut tasks = view.tasks.clone();
            match tasks.iter().position(|t| t.definition.id == c.task.id) {
                Some(index) => tasks[index] = entry,
                None if tasks.len() >= MAX_TASKS_PER_VIEW => return reject("too_many_tasks"),
                None => tasks.push(entry),
            }
            upsert_view(&mut d, View { tasks, ..view }, now);
        }
        Command::ViewTaskRemove(c) => {
            let view = live_view(read, &c.view_id)?;
            find_task(&view, &c.task_id)?;
            let used = view.actions.iter().any(|a| a.definition.implementation == ActionImpl::Task { task_id: c.task_id.clone() });
            if used {
                return reject("task_used_by_action");
            }
            let tasks = view.tasks.iter().filter(|t| t.definition.id != c.task_id).cloned().collect();
            upsert_view(&mut d, View { tasks, ..view }, now);
        }
        Command::ViewTaskRun(c) => {
            let view = live_view(read, &c.view_id)?;
            let ws = live_workspace(read, &view.workspace_id)?;
            let task = find_task(&view, &c.task_id)?;
            if !task.definition.enabled {
                return reject("task_disabled");
            }
            if read.run(&c.run_id).is_some() {
                return reject_as("already_exists", "rejection.run_exists");
            }
            validate_input(&task.definition.input, c.input.as_ref().unwrap_or(&serde_json::Value::Null)).map_err(|m| Rejection::with_message("invalid_input", m))?;
            let today = now.get(..10).unwrap_or(now);
            if read.task_runs_since(&view.id, today) >= MAX_TASK_RUNS_PER_DAY {
                return Err(Rejection::with_message(
                    "task_budget_exceeded",
                    Message::new("rejection.task_budget_exceeded").with("max", MAX_TASK_RUNS_PER_DAY),
                ));
            }
            let model_selection = task_model(read, &ws, &view, &task.definition.model)?;
            let input = c.input.clone().filter(|i| !i.is_null()).unwrap_or_else(|| json!({}));
            d.events.push(DomainEvent::RunUpserted {
                run: Run {
                    id: c.run_id.clone(),
                    view_id: view.id.clone(),
                    workspace_id: view.workspace_id.clone(),
                    kind: RunKind::Task,
                    parent_run_id: None,
                    status: RunStatus::Queued,
                    prompt: task.definition.instructions.clone(),
                    model_selection,
                    error: None,
                    task_id: Some(task.definition.id.clone()),
                    task_input: Some(input),
                    created_at: now.into(),
                    started_at: None,
                    completed_at: None,
                },
            });
            d.effects.push(EffectRequest {
                lane: task_lane(&view.id),
                kind: EffectKind::RunStart,
                payload: json!({ "runId": c.run_id }),
                dedupe_key: Some(run_start_key(&c.run_id)),
            });
        }
        Command::ViewActionSave(c) => {
            let view = live_view(read, &c.view_id)?;
            if let ActionImpl::Task { task_id } = &c.action.implementation {
                find_task(&view, task_id)?;
            }
            let entry = ViewAction { definition: c.action.clone(), updated_at: now.into() };
            let mut actions = view.actions.clone();
            match actions.iter().position(|a| a.definition.id == c.action.id) {
                Some(index) => actions[index] = entry,
                None if actions.len() >= MAX_ACTIONS_PER_VIEW => return reject("too_many_actions"),
                None => actions.push(entry),
            }
            upsert_view(&mut d, View { actions, ..view }, now);
        }
        Command::ViewActionRemove(c) => {
            let view = live_view(read, &c.view_id)?;
            if !view.actions.iter().any(|a| a.definition.id == c.action_id) {
                return reject("action_not_found");
            }
            let uses = |v: &View| v.uses.iter().any(|l| l.view_id == view.id && l.action_id == c.action_id);
            let users: Vec<View> =
                read.views_in_workspace(&view.workspace_id).into_iter().filter(|v| v.id != view.id && uses(v)).collect();
            if !users.is_empty() && !c.force.unwrap_or(false) {
                return Err(Rejection::with_message(
                    "action_in_use",
                    Message::new("rejection.action_in_use").with("count", users.len()),
                ));
            }
            for user in users {
                let links = user.uses.iter().filter(|l| !(l.view_id == view.id && l.action_id == c.action_id)).cloned().collect();
                upsert_view(&mut d, View { uses: links, ..user }, now);
            }
            let actions = view.actions.iter().filter(|a| a.definition.id != c.action_id).cloned().collect();
            upsert_view(&mut d, View { actions, ..view }, now);
        }
        Command::ViewLinkAdd(c) => {
            let view = live_view(read, &c.view_id)?;
            let target = live_view(read, &c.target_view_id)?;
            if target.id == view.id || target.workspace_id != view.workspace_id {
                return reject("invalid_link");
            }
            if !target.actions.iter().any(|a| a.definition.id == c.action_id) {
                return reject("action_not_found");
            }
            if view.uses.iter().any(|l| l.view_id == target.id && l.action_id == c.action_id) {
                return Ok(d);
            }
            if view.uses.len() >= MAX_LINKS_PER_VIEW {
                return reject("too_many_links");
            }
            let mut uses = view.uses.clone();
            uses.push(ActionLink { view_id: target.id, action_id: c.action_id.clone(), approved: false });
            upsert_view(&mut d, View { uses, ..view }, now);
        }
        Command::ViewLinkApprove(c) => {
            let view = live_view(read, &c.view_id)?;
            let mut uses = view.uses.clone();
            let Some(link) = uses.iter_mut().find(|l| l.view_id == c.target_view_id && l.action_id == c.action_id) else {
                return reject("link_not_found");
            };
            link.approved = c.approved;
            upsert_view(&mut d, View { uses, ..view }, now);
        }
        Command::ViewConnectionsSet(c) => {
            let view = live_view(read, &c.view_id)?;
            if let crate::connectors::ConnectorAccess::Only { connector_ids } = &c.access {
                // Connections of the view's own workspace only.
                if connector_ids.iter().any(|id| read.connector(id).is_none_or(|k| k.workspace_id != view.workspace_id)) {
                    return reject("connector_not_found");
                }
            }
            if view.connector_access == c.access {
                return Ok(d);
            }
            upsert_view(&mut d, View { connector_access: c.access.clone(), ..view }, now);
        }
        Command::MemoryFactSave(c) => {
            live_workspace(read, &c.workspace_id)?;
            let node = match read.memory_node(&c.node_id) {
                Some(n) if n.workspace_id != c.workspace_id || n.kind != NodeKind::Fact => return reject("memory_not_found"),
                Some(n) => MemoryNode { title: c.text.clone(), created_by: MemoryAuthor::User, updated_at: now.into(), ..n },
                None => new_node(&c.workspace_id, &c.node_id, NodeKind::Fact, &c.text, now),
            };
            d.events.push(DomainEvent::MemoryNodeUpserted { node });
        }
        Command::MemoryEntitySave(c) => {
            live_workspace(read, &c.workspace_id)?;
            let base = match read.memory_node(&c.node_id) {
                Some(n) if n.workspace_id != c.workspace_id || n.kind != NodeKind::Entity => return reject("memory_not_found"),
                Some(n) => n,
                None => new_node(&c.workspace_id, &c.node_id, NodeKind::Entity, &c.name, now),
            };
            d.events.push(DomainEvent::MemoryNodeUpserted {
                node: MemoryNode {
                    title: c.name.clone(),
                    body: c.note.clone(),
                    entity_kind: Some(c.entity_kind),
                    aliases: c.aliases.clone(),
                    updated_at: now.into(),
                    ..base
                },
            });
        }
        Command::MemoryNodeEdit(c) => {
            let node = memory_node(read, &c.workspace_id, &c.node_id)?;
            if node.kind != NodeKind::Topic {
                return reject("memory_not_found");
            }
            let mut tx = TreeTx::new(read, &c.workspace_id, MemoryAuthor::User, now);
            let change = TreeChange::Update { id: node.id, title: Some(c.title.clone()), short: Some(c.short.clone()), long: Some(c.body.clone()), items: vec![], sources_from: vec![] };
            tx.apply(change).map_err(tree_rejection)?;
            let (events, writes) = tx.finish();
            d.events.extend(events);
            d.writes.extend(writes);
        }
        Command::MemoryNodeMerge(c) => {
            let node = memory_node(read, &c.workspace_id, &c.node_id)?;
            if node.kind != NodeKind::Topic {
                return reject("memory_not_found");
            }
            let mut tx = TreeTx::new(read, &c.workspace_id, MemoryAuthor::User, now);
            let change = TreeChange::Merge {
                into: node.id,
                merge: c.merged_ids.clone(),
                title: c.title.clone(),
                short: c.short.clone(),
                long: Some(c.body.clone()),
            };
            tx.apply(change).map_err(tree_rejection)?;
            let (events, writes) = tx.finish();
            d.events.extend(events);
            d.writes.extend(writes);
        }
        Command::MemoryNodeRemove(c) => {
            let node = memory_node(read, &c.workspace_id, &c.node_id)?;
            if node.kind == NodeKind::Topic {
                // Tree nodes are only hidden: the consolidation may still bring them back.
                let mut tx = TreeTx::new(read, &c.workspace_id, MemoryAuthor::User, now);
                tx.apply(TreeChange::Delete { id: node.id, reason: "removed by the user".into() }).map_err(tree_rejection)?;
                let (events, writes) = tx.finish();
                d.events.extend(events);
                d.writes.extend(writes);
            } else {
                for edge in read.memory_edges(&node.id) {
                    d.events.push(DomainEvent::MemoryEdgeRemoved { workspace_id: node.workspace_id.clone(), edge_id: edge.id });
                }
                d.events.push(DomainEvent::MemoryNodeRemoved { workspace_id: node.workspace_id, node_id: node.id });
            }
        }
        Command::MemoryClear(c) => {
            live_workspace(read, &c.workspace_id)?;
            let mut kinds = vec![NodeKind::Topic];
            if c.profile {
                kinds.push(NodeKind::Fact);
            }
            if c.lexicon {
                kinds.push(NodeKind::Entity);
            }
            d.writes.push(Write::ClearMemoryWork { workspace_id: c.workspace_id.clone() });
            d.events.push(DomainEvent::MemoryCleared { workspace_id: c.workspace_id.clone(), kinds });
        }
        Command::MemoryEdgeSet(c) => {
            live_workspace(read, &c.workspace_id)?;
            let Some(edge) = read.memory_edge(&c.edge_id).filter(|e| e.workspace_id == c.workspace_id) else {
                return reject("memory_not_found");
            };
            d.events.push(DomainEvent::MemoryEdgeUpserted {
                edge: MemoryEdge { status: c.status, created_by: MemoryAuthor::User, updated_at: now.into(), ..edge },
            });
        }
        Command::MemoryEdgeAdd(c) => {
            let from = memory_node(read, &c.workspace_id, &c.from)?;
            let to = memory_node(read, &c.workspace_id, &c.to)?;
            if from.id == to.id || matches!(from.kind, NodeKind::Fact) || matches!(to.kind, NodeKind::Fact) {
                return reject("invalid_memory_link");
            }
            d.events.push(DomainEvent::MemoryEdgeUpserted { edge: user_edge(&c.workspace_id, &from.id, &to.id, c.kind, now) });
        }
        Command::ViewLinkRemove(c) => {
            let view = live_view(read, &c.view_id)?;
            if !view.uses.iter().any(|l| l.view_id == c.target_view_id && l.action_id == c.action_id) {
                return reject("link_not_found");
            }
            let uses = view.uses.iter().filter(|l| !(l.view_id == c.target_view_id && l.action_id == c.action_id)).cloned().collect();
            upsert_view(&mut d, View { uses, ..view }, now);
        }
    }
    Ok(d)
}
