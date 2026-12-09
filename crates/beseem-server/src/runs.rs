//! Runs one AI turn (outbox effect `run.start`). Turns of one view run one at a time
//! (one outbox lane per view), so messages sent during a turn are queued, or handed to
//! the running turn when its provider can take them (steering). Task runs
//! have their own lane and stay out of the view's conversation: no timeline items, no
//! change to the view's status, no provider session kept.

use crate::mcp::McpGateway;
use crate::orchestrator::{Commit, Orchestrator};
use crate::prompt::{build_system_prompt, build_task_input, build_task_prompt, build_turn_prompt};
use crate::providers::accounts::AccountService;
use crate::providers::{is_lost_session, Adapters, ProviderEvent, Steer, SteerInbox, TurnInput};
use crate::tools::{ToolkitKind, ViewToolkit};
use crate::util::now_iso;
use crate::worker::{EffectHandler, EffectRow};
use anyhow::Result;
use beseem_core::decide::{run_start_key, ReadModel};
use beseem_core::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const TEXT_FLUSH: Duration = Duration::from_millis(120);

struct LiveRun {
    cancel: CancellationToken,
    interrupted: bool,
    /// Set for a conversation turn whose provider takes messages while it runs.
    steer: Option<SteerTarget>,
}

struct SteerTarget {
    view_id: String,
    model: ModelSelection,
    sender: tokio::sync::mpsc::Sender<Steer>,
}

pub struct RunExecutor {
    orch: Arc<Orchestrator>,
    accounts: Arc<AccountService>,
    adapters: Adapters,
    gateway: Arc<McpGateway>,
    data_dir: PathBuf,
    base_url: Arc<Mutex<String>>,
    connectors: Arc<crate::connectors::service::ConnectorService>,
    live: Mutex<HashMap<String, LiveRun>>,
}

#[derive(Debug, Clone, PartialEq)]
struct Outcome {
    status: RunStatus,
    error: Option<Message>,
}

impl RunExecutor {
    pub fn new(
        orch: Arc<Orchestrator>,
        accounts: Arc<AccountService>,
        adapters: Adapters,
        gateway: Arc<McpGateway>,
        data_dir: PathBuf,
        base_url: Arc<Mutex<String>>,
        connectors: Arc<crate::connectors::service::ConnectorService>,
    ) -> Self {
        Self { orch, accounts, adapters, gateway, data_dir, base_url, connectors, live: Mutex::new(HashMap::new()) }
    }

    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<String, LiveRun>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Stops a running turn. A run with no live turn (left behind by a failure) is settled.
    pub fn interrupt(&self, run_id: &str) {
        if let Some(live) = self.live().get_mut(run_id) {
            live.interrupted = true;
            live.cancel.cancel();
            return;
        }
        if self.orch.run(run_id).is_some_and(|r| r.status.is_active()) {
            if let Err(error) = self.finish(run_id, RunStatus::Interrupted, None) {
                tracing::error!(%error, run_id, "settle failed");
            }
        }
    }

    /// Hands a message sent during a turn to that turn, when its provider can take it
    /// and the message asks for the same model. The queued run carrying the message
    /// settles only when the provider confirms; otherwise it simply runs next.
    pub fn steer(&self, queued_run_id: &str) {
        let Some(queued) = self.orch.run(queued_run_id).filter(|r| r.status == RunStatus::Queued && !r.is_task()) else { return };
        let live = self.live();
        let target = live.values().filter_map(|l| l.steer.as_ref()).find(|t| t.view_id == queued.view_id && t.model == queued.model_selection);
        if let Some(target) = target {
            if target.sender.try_send(Steer { id: queued.id.clone(), text: queued.prompt.clone() }).is_err() {
                tracing::debug!(run_id = queued_run_id, "turn no longer takes messages: queued");
            }
        }
    }

    /// The provider took a queued message into the running turn: that message's run is
    /// done (its answer is part of the running turn), and the message moves to where the
    /// AI read it in the conversation.
    fn settle_steered(&self, queued_run_id: &str) -> Result<()> {
        self.orch.commit(|store| {
            let Some(run) = store.run(queued_run_id).filter(|r| r.status == RunStatus::Queued) else { return Ok(None) };
            let now = now_iso();
            let mut events = Vec::new();
            if let Some(item) = store.item(&format!("{queued_run_id}:prompt")) {
                events.push(DomainEvent::ItemUpserted { item: Item { created_at: now.clone(), updated_at: now.clone(), ..item } });
            }
            events.push(DomainEvent::RunUpserted {
                run: Run { status: RunStatus::Completed, started_at: Some(now.clone()), completed_at: Some(now), ..run },
            });
            Ok(Some(Commit::events(events)))
        })
    }

    /// Settles active runs that no effect will ever move again. Safe at any time.
    pub fn reconcile(&self, effect_status: impl Fn(&str) -> Option<String>) -> usize {
        let active = self.orch.read(|s| s.active_runs());
        let mut settled = 0;
        for run in active {
            if self.live().contains_key(&run.id) {
                continue;
            }
            if matches!(effect_status(&run_start_key(&run.id)).as_deref(), Some("pending" | "leased")) {
                continue;
            }
            if self.finish(&run.id, RunStatus::Interrupted, Some(Message::new("run.interrupted_unexpectedly"))).is_ok() {
                settled += 1;
            }
        }
        settled
    }

    fn mark_running(&self, run_id: &str) -> Result<bool> {
        self.orch.write(|store| {
            let Some(run) = store.run(run_id).filter(|r| r.status == RunStatus::Queued) else { return Ok((None, false)) };
            let Some(view) = store.view(&run.view_id) else { return Ok((None, false)) };
            let now = now_iso();
            let is_task = run.is_task();
            let mut events = vec![DomainEvent::RunUpserted { run: Run { status: RunStatus::Running, started_at: Some(now.clone()), ..run } }];
            if !is_task {
                events.push(DomainEvent::ViewUpserted { view: View { status: ViewStatus::Running, updated_at: now, ..view } });
            }
            Ok((Some(Commit::events(events)), true))
        })
    }

    /// Settles a run and its view; closes items still streaming; adds the error item.
    fn finish(&self, run_id: &str, status: RunStatus, error: Option<Message>) -> Result<()> {
        self.orch.commit(|store| {
            let Some(run) = store.run(run_id) else { return Ok(None) };
            if !run.status.is_active() {
                return Ok(None);
            }
            let now = now_iso();
            let view_id = run.view_id.clone();
            let is_task = run.is_task();
            let mut events = vec![DomainEvent::RunUpserted {
                run: Run { status, error: error.clone(), completed_at: Some(now.clone()), ..run },
            }];
            if is_task {
                return Ok(Some(Commit::events(events)));
            }
            for item in store.items(&view_id, 200).into_iter().filter(|i| i.run_id == run_id && i.streaming) {
                let tool_status = match item.tool_status {
                    Some(ToolCallStatus::Running) => Some(ToolCallStatus::Failed),
                    other => other,
                };
                events.push(DomainEvent::ItemUpserted { item: Item { streaming: false, tool_status, updated_at: now.clone(), ..item } });
            }
            if let (RunStatus::Failed, Some(message)) = (status, &error) {
                events.push(DomainEvent::ItemUpserted {
                    item: Item {
                        id: format!("{run_id}:error"),
                        view_id: view_id.clone(),
                        run_id: run_id.into(),
                        kind: ItemKind::Error,
                        text: String::new(),
                        message: Some(message.clone()),
                        tool_name: None,
                        tool_status: None,
                        version: None,
                        streaming: false,
                        created_at: now.clone(),
                        updated_at: now.clone(),
                    },
                });
            }
            if let Some(view) = store.view(&view_id) {
                let others = store.active_runs().iter().any(|r| r.view_id == view_id && r.id != run_id && !r.is_task());
                let view_status = if others {
                    ViewStatus::Queued
                } else if status == RunStatus::Failed {
                    ViewStatus::Error
                } else {
                    ViewStatus::Idle
                };
                events.push(DomainEvent::ViewUpserted { view: View { status: view_status, updated_at: now, ..view } });
            }
            Ok(Some(Commit::events(events)))
        })
    }

    /// Timeline writes, only while the run is still running (late events are dropped).
    fn write_items(&self, run_id: &str, build: impl FnOnce(&crate::store::Store) -> Vec<Item>) -> Result<()> {
        self.orch.commit(|store| {
            if store.run(run_id).map(|r| r.status) != Some(RunStatus::Running) {
                return Ok(None);
            }
            Ok(Some(Commit::events(build(store).into_iter().map(|item| DomainEvent::ItemUpserted { item }).collect())))
        })
    }

    fn remember_session(&self, view_id: &str, account_id: &str, session: Option<&str>) -> Result<()> {
        self.orch.commit(|store| {
            let Some(mut view) = store.view(view_id) else { return Ok(None) };
            match session {
                Some(s) if view.provider_sessions.get(account_id).map(String::as_str) == Some(s) => return Ok(None),
                Some(s) => {
                    view.provider_sessions.insert(account_id.into(), s.into());
                }
                None => {
                    if view.provider_sessions.remove(account_id).is_none() {
                        return Ok(None);
                    }
                }
            }
            Ok(Some(Commit::events(vec![DomainEvent::ViewUpserted { view }])))
        })
    }

    fn text_item(store: &crate::store::Store, run: &Run, key: &str, text: &str, streaming: bool) -> Item {
        let id = format!("{}:text:{key}", run.id);
        let now = now_iso();
        Item {
            created_at: store.item(&id).map(|i| i.created_at).unwrap_or_else(|| now.clone()),
            id,
            view_id: run.view_id.clone(),
            run_id: run.id.clone(),
            kind: ItemKind::AssistantMessage,
            text: text.into(),
            message: None,
            tool_name: None,
            tool_status: None,
            version: None,
            streaming,
            updated_at: now,
        }
    }

    fn flush_texts(&self, run: &Run, texts: &mut HashMap<String, (String, bool)>) {
        if texts.is_empty() {
            return;
        }
        let batch: Vec<_> = texts.drain().collect();
        let result = self.write_items(&run.id, |store| {
            batch.iter().map(|(key, (text, done))| Self::text_item(store, run, key, text, !done)).collect()
        });
        if let Err(error) = result {
            tracing::error!(%error, "timeline write failed");
        }
    }

    /// One provider attempt. Returns the failure message, if any. Task runs (`record`
    /// false) leave no trace in the view's timeline and keep no session.
    async fn attempt(&self, run: &Run, mut input: TurnInput, record: bool) -> Option<Message> {
        let cancel = input.cancel.clone();
        let account_id = input.account.id.clone();
        let provider = input.account.provider;
        input.cancel = cancel.clone();
        let Some(adapter) = self.adapters.get(&provider) else {
            return Some(Message::new("run.provider_unavailable").with("provider", provider.display_name()));
        };
        let mut events = adapter.run_turn(input);
        let mut texts: HashMap<String, (String, bool)> = HashMap::new();
        let mut failed: Option<Message> = None;
        let mut completed = false;
        let mut flush_at: Option<tokio::time::Instant> = None;
        loop {
            let next = async {
                match flush_at {
                    Some(at) => tokio::time::timeout_at(at, events.recv()).await,
                    None => Ok(events.recv().await),
                }
            };
            match next.await {
                Err(_) => {
                    // flush timer
                    self.flush_texts(run, &mut texts);
                    flush_at = None;
                }
                Ok(None) => break,
                Ok(Some(event)) => {
                    if cancel.is_cancelled() {
                        break;
                    }
                    if !record {
                        match event {
                            ProviderEvent::Completed => completed = true,
                            ProviderEvent::Failed(message) => failed = Some(message),
                            _ => {}
                        }
                        continue;
                    }
                    match event {
                        ProviderEvent::Session(session) => {
                            if let Err(error) = self.remember_session(&run.view_id, &account_id, Some(&session)) {
                                tracing::error!(%error, "saving session failed");
                            }
                        }
                        ProviderEvent::Text { key, text, done } => {
                            texts.insert(key, (text, done));
                            if done {
                                self.flush_texts(run, &mut texts);
                                flush_at = None;
                            } else if flush_at.is_none() {
                                flush_at = Some(tokio::time::Instant::now() + TEXT_FLUSH);
                            }
                        }
                        ProviderEvent::Tool { key, name, status } => {
                            self.flush_texts(run, &mut texts);
                            flush_at = None;
                            let id = format!("{}:tool:{key}", run.id);
                            let result = self.write_items(&run.id, |store| {
                                let now = now_iso();
                                vec![Item {
                                    created_at: store.item(&id).map(|i| i.created_at).unwrap_or_else(|| now.clone()),
                                    id: id.clone(),
                                    view_id: run.view_id.clone(),
                                    run_id: run.id.clone(),
                                    kind: ItemKind::ToolCall,
                                    text: String::new(),
                                    message: None,
                                    tool_name: Some(name.clone()),
                                    tool_status: Some(status),
                                    version: None,
                                    streaming: status == ToolCallStatus::Running,
                                    updated_at: now,
                                }]
                            });
                            if let Err(error) = result {
                                tracing::error!(%error, "timeline write failed");
                            }
                        }
                        ProviderEvent::Completed => completed = true,
                        ProviderEvent::Failed(message) => failed = Some(message),
                        ProviderEvent::Steered(queued_run_id) => {
                            self.flush_texts(run, &mut texts);
                            flush_at = None;
                            if let Err(error) = self.settle_steered(&queued_run_id) {
                                tracing::error!(%error, "settling a steered run failed");
                            }
                        }
                    }
                }
            }
        }
        self.flush_texts(run, &mut texts);
        if failed.is_none() && !completed && !cancel.is_cancelled() {
            failed = Some(Message::new("run.stopped_unfinished").with("provider", provider.display_name()));
        }
        failed
    }

    async fn execute(&self, run: Run, live_cancel: CancellationToken) -> Option<Outcome> {
        let Some((view, workspace, account)) = self.orch.read(|s| {
            let view = s.view(&run.view_id)?;
            let workspace = s.workspace(&view.workspace_id)?;
            Some((view, workspace, s.account(&run.model_selection.account_id)))
        }) else {
            return Some(Outcome { status: RunStatus::Cancelled, error: None });
        };
        if view.archived_at.is_some() {
            return Some(Outcome { status: RunStatus::Cancelled, error: None });
        }
        let Some(account) = account else {
            return Some(Outcome { status: RunStatus::Failed, error: Some(Message::new("run.account_gone")) });
        };
        match self.mark_running(&run.id) {
            Ok(true) => {}
            Ok(false) => return None, // no longer queued: settled elsewhere
            Err(error) => return Some(Outcome { status: RunStatus::Failed, error: Some(Message::raw(format!("{error:#}"))) }),
        }

        // Preparing the CLI may download it: Stop must still work meanwhile.
        let executable = tokio::select! {
            result = self.accounts.executable(account.provider) => result,
            _ = live_cancel.cancelled() => {
                let interrupted = self.live().get(&run.id).is_some_and(|l| l.interrupted);
                return Some(Outcome {
                    status: RunStatus::Interrupted,
                    error: (!interrupted).then(|| Message::new("run.interrupted_by_shutdown")),
                });
            }
        };
        let executable = match executable {
            Ok(exe) => exe,
            Err(error) => {
                return Some(Outcome {
                    status: RunStatus::Failed,
                    error: Some(Message::new("run.setup_failed").with("provider", account.provider.display_name()).with("detail", format!("{error:#}"))),
                })
            }
        };
        let is_task = run.is_task();
        let task = run.task_id.as_ref().and_then(|id| view.tasks.iter().find(|t| &t.definition.id == id)).cloned();
        if is_task && task.is_none() {
            return Some(Outcome { status: RunStatus::Failed, error: Some(Message::new("run.task_gone")) });
        }
        let model = match (run.model_selection.model.as_str(), self.adapters.get(&account.provider)) {
            (FAST_MODEL, _) => self.accounts.fast_model(&account).await,
            (BALANCED_MODEL, _) => self.accounts.balanced_model(&account).await,
            (model, _) => model.to_string(),
        };
        let kind = if is_task { ToolkitKind::Task } else { ToolkitKind::Builder };
        let toolkit = Arc::new(ViewToolkit::new(self.orch.clone(), run.id.clone(), kind).with_connectors(self.connectors.clone()));
        let token = self.gateway.issue(toolkit.clone());
        let _revoke = Revoke { gateway: self.gateway.clone(), token: token.clone() };
        let working_directory = self.data_dir.join("views").join(&view.id);
        if let Err(error) = std::fs::create_dir_all(&working_directory) {
            return Some(Outcome { status: RunStatus::Failed, error: Some(Message::raw(error.to_string())) });
        }
        let base_url = self.base_url.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let (instructions, prompt) = match &task {
            Some(task) => {
                let input = run.task_input.clone().unwrap_or(serde_json::Value::Null);
                let memory = self.orch.read(|s| crate::memory::prompt_context(s, &workspace.id, &input.to_string()));
                (build_task_prompt(&view, &workspace, &task.definition), build_task_input(&input, &memory))
            }
            None => {
                let about = if view.current_version == 0 { format!("{}\n{}", view.need, run.prompt) } else { run.prompt.clone() };
                let memory = self.orch.read(|s| crate::memory::prompt_context(s, &workspace.id, &about));
                let label = self.orch.read(|s| s.version(&view.id, view.current_version).map(|v| v.label())).unwrap_or_default();
                (build_system_prompt(&view, &workspace), build_turn_prompt(&view, &label, &memory, &run.prompt))
            }
        };
        // A conversation turn takes the messages sent while it runs, if its provider can.
        let steer: Option<SteerInbox> = match self.adapters.get(&account.provider) {
            Some(adapter) if adapter.can_steer() && !is_task => {
                let (sender, receiver) = tokio::sync::mpsc::channel(16);
                if let Some(live) = self.live().get_mut(&run.id) {
                    live.steer = Some(SteerTarget { view_id: view.id.clone(), model: run.model_selection.clone(), sender });
                }
                Some(Arc::new(tokio::sync::Mutex::new(receiver)))
            }
            _ => None,
        };
        let make_input = |resume: Option<String>| TurnInput {
            steer: steer.clone(),
            account: account.clone(),
            executable: executable.clone(),
            model: model.clone(),
            instructions: instructions.clone(),
            prompt: prompt.clone(),
            resume_session_id: resume,
            toolkit: toolkit.clone(),
            mcp_url: format!("{base_url}/mcp"),
            mcp_token: token.clone(),
            working_directory: working_directory.clone(),
            env: self.accounts.env(&account),
            cancel: live_cancel.clone(),
        };

        // A task starts fresh each time: no conversation to resume.
        let resume = if is_task { None } else { view.provider_sessions.get(&account.id).cloned() };
        let mut failed = self.attempt(&run, make_input(resume.clone()), !is_task).await;
        // Only a conversation the provider no longer knows is dropped; any other failure
        // (usage limit, login…) keeps the view's history for the next turn.
        if let (Some(message), Some(_)) = (&failed, &resume) {
            if is_lost_session(message) && !live_cancel.is_cancelled() {
                let _ = self.remember_session(&view.id, &account.id, None);
                failed = self.attempt(&run, make_input(None), !is_task).await;
            }
        }
        if live_cancel.is_cancelled() {
            let interrupted = self.live().get(&run.id).is_some_and(|l| l.interrupted);
            return Some(Outcome {
                status: RunStatus::Interrupted,
                error: (!interrupted).then(|| Message::new("run.interrupted_by_shutdown")),
            });
        }
        Some(match failed {
            Some(message) => Outcome { status: RunStatus::Failed, error: Some(message) },
            None if is_task && !toolkit.result_saved() => Outcome { status: RunStatus::Failed, error: Some(Message::new("run.task_no_result")) },
            None => Outcome { status: RunStatus::Completed, error: None },
        })
    }
}

struct LiveGuard<'a> {
    executor: &'a RunExecutor,
    run_id: String,
}

impl Drop for LiveGuard<'_> {
    fn drop(&mut self) {
        self.executor.live().remove(&self.run_id);
        self.executor.orch.activity().end(&self.run_id);
    }
}

struct Revoke {
    gateway: Arc<McpGateway>,
    token: String,
}

impl Drop for Revoke {
    fn drop(&mut self) {
        self.gateway.revoke(&self.token);
    }
}

impl EffectHandler for RunExecutor {
    async fn run(&self, effect: EffectRow, cancel: CancellationToken) -> Result<()> {
        let Some(run_id) = effect.payload.get("runId").and_then(|v| v.as_str()).map(str::to_string) else {
            return Ok(());
        };
        let Some(run) = self.orch.run(&run_id) else { return Ok(()) };
        if run.status != RunStatus::Queued {
            return Ok(()); // cancelled before it started
        }
        // Registered before the run is marked running, so an interrupt always finds it.
        let live_cancel = cancel.child_token();
        self.live().insert(run_id.clone(), LiveRun { cancel: live_cancel.clone(), interrupted: false, steer: None });
        // Even if the turn panics, the run leaves `live`, so reconcile() can settle it.
        let _live = LiveGuard { executor: self, run_id: run_id.clone() };
        let outcome = self.execute(run, live_cancel).await;
        if let Some(outcome) = outcome {
            // If settling fails, reconcile() or a Stop settles it later.
            if let Err(error) = self.finish(&run_id, outcome.status, outcome.error) {
                tracing::error!(%error, run_id, "could not settle run");
            }
        }
        // `_live` drops here, after settling, so a Stop arriving meanwhile cannot
        // overwrite the outcome.
        Ok(())
    }

    async fn recover(&self, effect: EffectRow) {
        let Some(run_id) = effect.payload.get("runId").and_then(|v| v.as_str()) else { return };
        if self.orch.run(run_id).is_some_and(|r| r.status.is_active()) {
            let _ = self.finish(run_id, RunStatus::Interrupted, Some(Message::new("run.interrupted_by_restart")));
        }
    }

    async fn give_up(&self, effect: EffectRow, error: String) {
        if let Some(run_id) = effect.payload.get("runId").and_then(|v| v.as_str()) {
            let _ = self.finish(run_id, RunStatus::Failed, Some(Message::new("run.start_failed").with("detail", error)));
        }
    }
}
