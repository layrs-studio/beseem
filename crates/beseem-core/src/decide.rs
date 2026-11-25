//! The decision step: from the current state and a command, compute the events,
//! the side effects to run after commit and the extra writes. No I/O here.

use crate::commands::*;
use crate::entities::*;
use crate::events::DomainEvent;
use crate::Rejection;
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    RunStart,
}

impl EffectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EffectKind::RunStart => "run.start",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "run.start" => Some(EffectKind::RunStart),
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
}

/// Out-of-band signals acted on after commit (no state of their own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    InterruptRun(String),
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

fn reject<T>(code: &str, message: &str) -> Result<T, Rejection> {
    Err(Rejection::new(code, message))
}

fn live_workspace(read: &impl ReadModel, id: &str) -> Result<Workspace, Rejection> {
    let Some(ws) = read.workspace(id) else { return reject("workspace_not_found", "Workspace introuvable.") };
    if ws.archived_at.is_some() {
        return reject("workspace_archived", "Ce workspace est archivé.");
    }
    Ok(ws)
}

fn live_view(read: &impl ReadModel, id: &str) -> Result<View, Rejection> {
    let Some(view) = read.view(id) else { return reject("view_not_found", "Vue introuvable.") };
    if view.archived_at.is_some() {
        return reject("view_archived", "Cette vue est archivée.");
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
        return reject(
            "no_account",
            "Aucun compte IA n'est attribué à ce workspace. Connectez Claude ou ChatGPT dans les réglages.",
        );
    };
    if !ws.account_ids.contains(&candidate.account_id) {
        return reject("account_not_in_workspace", "Ce compte IA n'est pas attribué à ce workspace.");
    }
    if read.account(&candidate.account_id).is_none() {
        return reject("account_not_found", "Compte IA introuvable.");
    }
    Ok(candidate)
}

fn queue_run(view: &View, run_id: &str, prompt: &str, model: ModelSelection, now: &str) -> (Vec<DomainEvent>, EffectRequest) {
    let run = Run {
        id: run_id.into(),
        view_id: view.id.clone(),
        workspace_id: view.workspace_id.clone(),
        kind: RunKind::User,
        parent_run_id: None,
        status: RunStatus::Queued,
        prompt: prompt.into(),
        model_selection: model,
        error: None,
        created_at: now.into(),
        started_at: None,
        completed_at: None,
    };
    let item = Item {
        id: format!("{run_id}:prompt"),
        view_id: view.id.clone(),
        run_id: run_id.into(),
        kind: ItemKind::UserMessage,
        text: prompt.into(),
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

pub fn decide(read: &impl ReadModel, command: &Command, now: &str) -> Result<Decision, Rejection> {
    let mut d = Decision::default();
    match command {
        Command::WorkspaceCreate(c) => {
            if read.workspace(&c.workspace_id).is_some() {
                return reject("already_exists", "Ce workspace existe déjà.");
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
                    return reject("account_not_found", "Compte IA introuvable.");
                }
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            if let Some(m) = &c.default_model {
                if !ids.contains(&m.account_id) {
                    return reject("account_not_in_workspace", "Le modèle par défaut doit utiliser un compte attribué.");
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
        Command::ViewCreate(c) => {
            let ws = live_workspace(read, &c.workspace_id)?;
            if read.view(&c.view_id).is_some() {
                return reject("already_exists", "Cette vue existe déjà.");
            }
            if read.run(&c.run_id).is_some() {
                return reject("already_exists", "Cette exécution existe déjà.");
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
            d.events.push(DomainEvent::ViewUpserted {
                view: View { archived_at: Some(now.into()), updated_at: now.into(), ..view },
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
                return reject("already_exists", "Cette exécution existe déjà.");
            }
            let model = resolve_model(read, &ws, c.model_selection.as_ref(), view.model_selection.as_ref())?;
            let (events, effect) = queue_run(&view, &c.run_id, &c.text, model.clone(), now);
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
                return reject("version_not_found", "Version introuvable.");
            };
            if c.version == view.current_version {
                return reject("already_current", "C'est déjà la version affichée.");
            }
            let version = view.latest_version + 1;
            let restored = ViewVersion {
                view_id: view.id.clone(),
                version,
                html: source.html,
                summary: format!("Retour à la version {}", c.version),
                author: VersionAuthor::User,
                run_id: None,
                created_at: now.into(),
            };
            let item = Item {
                id: format!("{}:restore", c.command_id),
                view_id: view.id.clone(),
                run_id: String::new(),
                kind: ItemKind::ViewChange,
                text: restored.summary.clone(),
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
            let Some(run) = read.run(&c.run_id) else { return reject("run_not_found", "Exécution introuvable.") };
            match run.status {
                RunStatus::Queued => {
                    let still_queued = read.active_runs().iter().any(|r| r.view_id == run.view_id && r.id != run.id);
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
                _ => return reject("run_finished", "Cette exécution est déjà terminée."),
            }
        }
    }
    Ok(d)
}
