//! The memory of each workspace: retrieval (no AI), the ingestion agent (the fast
//! model with the memory tools, in the background, on one lane per workspace) and the
//! daily consolidation (the balanced model, on a lane of its own: filing goes on meanwhile).

pub mod agent;
pub mod consolidation;
pub mod links;
pub mod retrieval;

use crate::mcp::McpGateway;
use crate::orchestrator::{Commit, Orchestrator};
use crate::providers::accounts::AccountService;
use crate::providers::{Adapters, ProviderEvent, TurnInput};
use crate::runs::RunExecutor;
use crate::store::Store;
use crate::tools::ViewToolkit;
use crate::worker::{EffectHandler, EffectRow};
use anyhow::{anyhow, bail, Result};
use beseem_core::decide::{EffectKind, EffectRequest, ReadModel, Write};
use beseem_core::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How long one turn of the ingestion agent may take (it reads and writes the tree).
pub const TURN_TIMEOUT: Duration = Duration::from_secs(900);

/// How a turn of the agent ended.
pub struct TurnOutcome {
    /// The provider's conversation, to resume on the next turn.
    pub session_id: Option<String>,
    /// The last message.
    pub text: String,
    /// The provider's error, if the turn failed.
    pub failed: Option<Message>,
}

/// Turns of the fast model of a workspace's account, with a toolkit.
pub struct ModelCaller {
    pub orch: Arc<Orchestrator>,
    pub accounts: Arc<AccountService>,
    pub adapters: Adapters,
    pub gateway: Arc<McpGateway>,
    pub data_dir: PathBuf,
    pub base_url: Arc<Mutex<String>>,
    /// The workspace's connections, for the consolidation's reading tools.
    pub connectors: Option<Arc<crate::connectors::service::ConnectorService>>,
}

/// Which memory work a model is chosen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryRole {
    /// The ingestion agent (default: the account's fast model).
    Ingest,
    /// The consolidation (default: the account's balanced model).
    Consolidation,
}

impl ModelCaller {
    /// The account and model a memory role uses: the workspace's choice for it when its
    /// account is still attributed, else the memory account with the role's default
    /// (fast or balanced). "@fast" and "@balanced" name those defaults on any account.
    pub async fn model_for(&self, workspace_id: &str, role: MemoryRole) -> Result<(Account, String)> {
        let chosen = self.orch.read(|s| {
            let ws = s.workspace(workspace_id)?;
            let selection = match role {
                MemoryRole::Ingest => ws.ingest_model.clone(),
                MemoryRole::Consolidation => ws.consolidation_model.clone(),
            }?;
            if !ws.account_ids.contains(&selection.account_id) {
                return None;
            }
            s.account(&selection.account_id).map(|account| (account, selection.model))
        });
        let default = match role {
            MemoryRole::Ingest => FAST_MODEL,
            MemoryRole::Consolidation => BALANCED_MODEL,
        };
        let (account, model) = match chosen {
            Some(found) => found,
            None => (self.account(workspace_id)?, default.to_string()),
        };
        let model = match model.as_str() {
            FAST_MODEL => self.accounts.fast_model(&account).await,
            BALANCED_MODEL => self.accounts.balanced_model(&account).await,
            _ => model,
        };
        Ok((account, model))
    }

    /// The account memory work uses: the workspace's default one, else the first attributed.
    pub fn account(&self, workspace_id: &str) -> Result<Account> {
        self.orch
            .read(|s| {
                let ws = s.workspace(workspace_id)?;
                let preferred = ws.default_model.as_ref().map(|m| m.account_id.clone());
                preferred.into_iter().chain(ws.account_ids.iter().cloned()).find_map(|id| s.account(&id))
            })
            .ok_or_else(|| anyhow!("no AI account is attributed to this workspace"))
    }

    /// One turn, resuming `resume` if given. A provider failure is in the outcome;
    /// errors are for what kept the turn from running.
    #[allow(clippy::too_many_arguments)]
    pub async fn turn(
        &self,
        account: &Account,
        model: &str,
        workspace_id: &str,
        instructions: &str,
        prompt: &str,
        resume: Option<String>,
        toolkit: Arc<ViewToolkit>,
        timeout: Duration,
    ) -> Result<TurnOutcome> {
        let adapter = self.adapters.get(&account.provider).ok_or_else(|| anyhow!("provider unavailable"))?;
        let executable = self.accounts.executable(account.provider).await?;
        let token = self.gateway.issue(toolkit.clone());
        let (gateway, issued) = (self.gateway.clone(), token.clone());
        let _revoke = scopeguard(move || gateway.revoke(&issued));
        // One folder per workspace: providers keep their conversations by folder.
        let working_directory = self.data_dir.join("memory").join(workspace_id);
        std::fs::create_dir_all(&working_directory)?;
        let cancel = CancellationToken::new();
        let _cancel = cancel.clone().drop_guard();
        let base_url = self.base_url.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let input = TurnInput {
            steer: None,
            model: model.to_string(),
            env: self.accounts.env(account),
            account: account.clone(),
            executable,
            instructions: instructions.into(),
            prompt: prompt.into(),
            resume_session_id: resume,
            toolkit,
            mcp_url: format!("{base_url}/mcp"),
            mcp_token: token,
            working_directory,
            cancel,
        };
        let mut events = adapter.run_turn(input);
        let collect = async {
            let mut texts: BTreeMap<String, String> = BTreeMap::new();
            let mut order: Vec<String> = Vec::new();
            let (mut session_id, mut failed, mut completed) = (None, None, false);
            while let Some(event) = events.recv().await {
                match event {
                    ProviderEvent::Session(id) => session_id = Some(id),
                    ProviderEvent::Text { key, text, .. } => {
                        if !order.contains(&key) {
                            order.push(key.clone());
                        }
                        texts.insert(key, text);
                    }
                    ProviderEvent::Failed(message) => failed = Some(message),
                    ProviderEvent::Completed => completed = true,
                    // Keep reading until the turn ends: the provider cleans up after it.
                    _ => {}
                }
            }
            if failed.is_none() && !completed {
                failed = Some(Message::new("run.stopped_unfinished").with("provider", account.provider.display_name()));
            }
            let text = order.last().and_then(|k| texts.get(k)).cloned().unwrap_or_default();
            TurnOutcome { session_id, text, failed }
        };
        tokio::time::timeout(timeout, collect).await.map_err(|_| anyhow!("the memory agent did not finish in time"))
    }
}

fn scopeguard(f: impl FnOnce()) -> impl Drop {
    struct Guard<F: FnOnce()>(Option<F>);
    impl<F: FnOnce()> Drop for Guard<F> {
        fn drop(&mut self) {
            if let Some(f) = self.0.take() {
                f();
            }
        }
    }
    Guard(Some(f))
}

pub struct MemoryService {
    pub orch: Arc<Orchestrator>,
    pub models: ModelCaller,
}

impl MemoryService {
    fn agent(&self) -> agent::Agent<'_> {
        agent::Agent { orch: &self.orch, models: &self.models }
    }

    pub fn queue_ingest(&self, workspace_id: &str, request: IngestRequest) -> Result<String> {
        agent::queue(&self.orch, workspace_id, request)
    }

    fn consolidator(&self) -> consolidation::Consolidator<'_> {
        consolidation::Consolidator { orch: &self.orch, models: &self.models }
    }

    /// Queues a consolidation of a workspace's memory now (or returns the one queued).
    /// `full`: over the whole tree, not only what changed.
    pub fn consolidate(&self, workspace_id: &str, full: bool) -> Result<MemoryConsolidation> {
        consolidation::queue(&self.orch, workspace_id, ConsolidationTrigger::Manual, full)
    }

    /// Queues the daily consolidations that are due at `now`.
    pub fn schedule_consolidations(&self, now: chrono::DateTime<chrono::Local>) -> usize {
        consolidation::schedule(&self.orch, now)
    }

    fn requeue(&self, effect: &EffectRow) {
        let lane = effect.lane.clone();
        let (kind, payload) = (effect.kind, effect.payload.clone());
        let _ = self.orch.commit(|_| {
            Ok(Some(Commit {
                effects: vec![EffectRequest { lane, kind, payload, dedupe_key: Some(format!("{}:retry:{}", kind.as_str(), uuid::Uuid::new_v4().simple())) }],
                ..Default::default()
            }))
        });
    }

    /// The worker gave up: what was tried and is still queued failed.
    fn give_up(&self, workspace_id: &str, error: &str) {
        let _ = self.orch.commit(|store| {
            let now = crate::util::now_iso();
            let writes: Vec<Write> = store
                .queued_ingests(workspace_id, 1000)
                .into_iter()
                .filter(|i| i.attempts > 0)
                .map(|i| Write::SettleIngest { id: i.id, status: "failed".into(), error: Some(error.chars().take(500).collect()), at: now.clone() })
                .collect();
            Ok((!writes.is_empty()).then(|| Commit { writes, ..Default::default() }))
        });
    }
}

/// The memory section of a prompt: the workspace's profile and what the memory knows
/// about `text`, as pointers the AI can open with the memory tools.
pub fn prompt_context(store: &Store, workspace_id: &str, text: &str) -> String {
    let profile = retrieval::profile(store, workspace_id);
    let packet = retrieval::context_packet(store, workspace_id, text, retrieval::PACKET_CHARS);
    let mut out = String::new();
    if !profile.is_empty() {
        out.push_str("How the person works (always follow it):\n");
        out.push_str(&profile);
    }
    if !packet.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("What the memory knows (open an id with memory_get, browse with memory_tree, search with memory_search):\n");
        out.push_str(&packet);
        out.push('\n');
    }
    out
}

/// Routes outbox effects: AI turns to the run executor, memory work to the memory service.
pub struct EffectRouter {
    pub runs: Arc<RunExecutor>,
    pub memory: Arc<MemoryService>,
}

fn consolidation_id(effect: &EffectRow) -> Option<String> {
    effect.payload.get("consolidationId").and_then(|v| v.as_str()).map(str::to_string)
}

/// The workspace of a memory effect.
fn effect_workspace(effect: &EffectRow) -> Option<String> {
    effect.payload.get("workspaceId").and_then(|v| v.as_str()).map(str::to_string)
}

impl EffectHandler for EffectRouter {
    async fn run(&self, effect: EffectRow, cancel: CancellationToken) -> Result<()> {
        match effect.kind {
            EffectKind::RunStart => self.runs.run(effect, cancel).await,
            EffectKind::MemoryIngest => {
                let Some(workspace_id) = effect_workspace(&effect) else { return Ok(()) };
                let agent = self.memory.agent();
                tokio::select! {
                    result = agent.run(&workspace_id) => result,
                    _ = cancel.cancelled() => bail!("stopped"),
                }
            }
            EffectKind::MemoryConsolidate => {
                let (Some(workspace_id), Some(id)) = (effect_workspace(&effect), consolidation_id(&effect)) else { return Ok(()) };
                let consolidator = self.memory.consolidator();
                tokio::select! {
                    result = consolidator.run(&workspace_id, &id) => result,
                    _ = cancel.cancelled() => bail!("stopped"),
                }
            }
        }
    }

    async fn recover(&self, effect: EffectRow) {
        match effect.kind {
            EffectKind::RunStart => self.runs.recover(effect).await,
            // Memory work can simply start again (a consolidation from the start).
            EffectKind::MemoryIngest | EffectKind::MemoryConsolidate => self.memory.requeue(&effect),
        }
    }

    async fn give_up(&self, effect: EffectRow, error: String) {
        match effect.kind {
            EffectKind::RunStart => self.runs.give_up(effect, error).await,
            EffectKind::MemoryIngest => {
                if let Some(workspace_id) = effect_workspace(&effect) {
                    self.memory.give_up(&workspace_id, &error);
                }
            }
            EffectKind::MemoryConsolidate => {
                if let Some(id) = consolidation_id(&effect) {
                    consolidation::fail(&self.memory.orch, &id, &error, 0);
                }
            }
        }
    }
}

/// A fact noted by a view's AI or the user.
pub fn note_fact(orch: &Orchestrator, workspace_id: &str, text: &str, by: MemoryAuthor) -> Result<String> {
    let text: String = text.trim().chars().take(500).collect();
    if text.is_empty() {
        bail!("The fact is empty.");
    }
    let id = format!("mem_{}", uuid::Uuid::new_v4().simple());
    orch.commit(|store| {
        // The same fact twice is one fact.
        let exists = store.memory_nodes(workspace_id, NodeKind::Fact, 500).iter().any(|f| normalize_name(&f.title) == normalize_name(&text));
        if exists {
            return Ok(None);
        }
        let now = crate::util::now_iso();
        let mut node = beseem_core::decide::new_node(workspace_id, &id, NodeKind::Fact, &text, &now);
        node.created_by = by;
        Ok(Some(Commit::events(vec![DomainEvent::MemoryNodeUpserted { node }])))
    })?;
    Ok(id)
}

/// An entry of the lexicon written by an AI: merged into the entity it names, if any.
pub fn note_entity(orch: &Orchestrator, workspace_id: &str, name: &str, kind: EntityKind, aliases: &[String], note: &str, by: MemoryAuthor) -> Result<String> {
    let name: String = name.trim().chars().take(120).collect();
    if name.chars().count() < 2 {
        bail!("The name is too short.");
    }
    orch.write(|store| {
        let now = crate::util::now_iso();
        let mut probes = vec![name.clone()];
        probes.extend(aliases.iter().cloned());
        let existing = probes.iter().find_map(|p| retrieval::match_entities(store, workspace_id, p).into_iter().next()).and_then(|id| store.memory_node(&id));
        let mut node = existing.unwrap_or_else(|| {
            let mut n = beseem_core::decide::new_node(workspace_id, &format!("mem_{}", uuid::Uuid::new_v4().simple()), NodeKind::Entity, &name, &now);
            n.created_by = by;
            n
        });
        node.entity_kind = Some(kind);
        for alias in aliases.iter().map(|a| a.trim().chars().take(120).collect::<String>()).filter(|a| !a.is_empty()) {
            if normalize_name(&alias) != normalize_name(&node.title) && !node.aliases.iter().any(|x| normalize_name(x) == normalize_name(&alias)) {
                node.aliases.push(alias);
            }
        }
        if !note.trim().is_empty() {
            node.body = note.trim().chars().take(1000).collect();
        }
        node.updated_at = now;
        let id = node.id.clone();
        Ok((Some(Commit::events(vec![DomainEvent::MemoryNodeUpserted { node }])), id))
    })
}

/// Proposes that two lexicon entries are the same: the user confirms (memory page).
pub fn suggest_same(orch: &Orchestrator, workspace_id: &str, from: &str, to: &str, by: MemoryAuthor) -> Result<bool> {
    orch.write(|store| {
        let entity = |id: &str| store.memory_node(id).filter(|n| n.workspace_id == workspace_id && n.kind == NodeKind::Entity);
        if from == to || entity(from).is_none() || entity(to).is_none() {
            return Ok((None, false));
        }
        // Either way round, once: and never again once the user answered.
        if [edge_id(from, EdgeKind::SameAs, to), edge_id(to, EdgeKind::SameAs, from)].iter().any(|id| store.memory_edge(id).is_some()) {
            return Ok((None, false));
        }
        let now = crate::util::now_iso();
        let edge = MemoryEdge {
            id: edge_id(from, EdgeKind::SameAs, to),
            workspace_id: workspace_id.into(),
            from: from.into(),
            to: to.into(),
            kind: EdgeKind::SameAs,
            label: String::new(),
            confidence: 0.7,
            status: EdgeStatus::Suggested,
            created_by: by,
            created_at: now.clone(),
            updated_at: now,
        };
        Ok((Some(Commit::events(vec![DomainEvent::MemoryEdgeUpserted { edge }])), true))
    })
}

/// Everything the memory page shows for a workspace (deleted tree nodes are left out).
pub fn snapshot(store: &Store, workspace_id: &str) -> serde_json::Value {
    let mut nodes: Vec<MemoryNode> = Vec::new();
    nodes.extend(store.memory_nodes(workspace_id, NodeKind::Fact, 500));
    nodes.extend(store.memory_nodes(workspace_id, NodeKind::Entity, 5000));
    nodes.extend(store.memory_nodes(workspace_id, NodeKind::Topic, 20_000).into_iter().filter(|n| n.deleted_at.is_none()));
    let edges = store.memory_all_edges(workspace_id, 10_000);
    // Deleted nodes are not shown, but their changes wait for the consolidation too.
    let deleted_changes: serde_json::Map<String, serde_json::Value> =
        store.memory_tombstones(workspace_id).into_iter().map(|n| (n.id, json!(n.changes))).collect();
    json!({
        "workspaceId": workspace_id,
        "nodes": nodes,
        "edges": edges,
        "consolidation": {
            "current": store.memory_consolidation_active(workspace_id),
            "last": store.memory_consolidation_last(workspace_id, false),
            "lastDone": store.memory_consolidation_last(workspace_id, true),
            "deletedChanges": deleted_changes,
        },
    })
}

/// The memory snapshot with what its running consolidation is doing now (kept in memory,
/// not in the store), so a page opened or reloaded meanwhile shows it at once.
pub fn live_snapshot(orch: &Orchestrator, workspace_id: &str) -> serde_json::Value {
    let (mut snap, current) = orch.read(|s| (snapshot(s, workspace_id), s.memory_consolidation_active(workspace_id)));
    let activity = current.and_then(|c| orch.consolidation_activity().get(&c.id));
    snap["consolidation"]["activity"] = json!(activity);
    snap
}
