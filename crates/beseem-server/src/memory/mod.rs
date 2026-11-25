//! The memory of each workspace: retrieval (no AI), ingestion and topic summaries (one
//! small-model call each, in the background, on one lane per workspace).

pub mod ingest;
pub mod retrieval;

use crate::mcp::McpGateway;
use crate::orchestrator::{Commit, Orchestrator};
use crate::providers::accounts::AccountService;
use crate::providers::{Adapters, ProviderEvent, TurnInput};
use crate::runs::RunExecutor;
use crate::store::Store;
use crate::tools::{ToolkitKind, ViewToolkit};
use crate::worker::{EffectHandler, EffectRow};
use anyhow::{anyhow, bail, Result};
use beseem_core::decide::{EffectKind, EffectRequest, ReadModel};
use beseem_core::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const MODEL_TIMEOUT: Duration = Duration::from_secs(180);

/// One tool-less call to the fast model of a workspace's account.
pub struct ModelCaller {
    pub orch: Arc<Orchestrator>,
    pub accounts: Arc<AccountService>,
    pub adapters: Adapters,
    pub gateway: Arc<McpGateway>,
    pub data_dir: PathBuf,
    pub base_url: Arc<Mutex<String>>,
}

impl ModelCaller {
    /// The account memory work uses: the workspace's default one, else the first attributed.
    fn account(&self, workspace_id: &str) -> Result<Account> {
        self.orch
            .read(|s| {
                let ws = s.workspace(workspace_id)?;
                let preferred = ws.default_model.as_ref().map(|m| m.account_id.clone());
                preferred.into_iter().chain(ws.account_ids.iter().cloned()).find_map(|id| s.account(&id))
            })
            .ok_or_else(|| anyhow!("no AI account is attributed to this workspace"))
    }

    pub async fn ask(&self, workspace_id: &str, instructions: &str, prompt: &str) -> Result<String> {
        let account = self.account(workspace_id)?;
        let adapter = self.adapters.get(&account.provider).ok_or_else(|| anyhow!("provider unavailable"))?;
        let executable = self.accounts.executable(account.provider).await?;
        let toolkit = Arc::new(ViewToolkit::new(self.orch.clone(), String::new(), ToolkitKind::Memory));
        let token = self.gateway.issue(toolkit.clone());
        let (gateway, issued) = (self.gateway.clone(), token.clone());
        let _revoke = scopeguard(move || gateway.revoke(&issued));
        let working_directory = self.data_dir.join("memory").join(workspace_id);
        std::fs::create_dir_all(&working_directory)?;
        let cancel = CancellationToken::new();
        let _cancel = cancel.clone().drop_guard();
        let base_url = self.base_url.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let input = TurnInput {
            steer: None,
            model: self.accounts.fast_model(&account).await,
            env: self.accounts.env(&account),
            account,
            executable,
            instructions: instructions.into(),
            prompt: prompt.into(),
            resume_session_id: None,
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
            while let Some(event) = events.recv().await {
                match event {
                    ProviderEvent::Text { key, text, .. } => {
                        if !order.contains(&key) {
                            order.push(key.clone());
                        }
                        texts.insert(key, text);
                    }
                    ProviderEvent::Failed(message) => bail!("{message}"),
                    // Keep reading until the turn ends: the provider cleans up after it.
                    _ => {}
                }
            }
            // The answer is the last message (earlier ones can be thinking aloud).
            Ok(order.last().and_then(|k| texts.get(k)).cloned().unwrap_or_default())
        };
        tokio::time::timeout(MODEL_TIMEOUT, collect).await.map_err(|_| anyhow!("the model did not answer in time"))?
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
    fn ingestor(&self) -> ingest::Ingestor<'_> {
        ingest::Ingestor { orch: &self.orch, models: &self.models }
    }

    pub fn queue_ingest(&self, workspace_id: &str, request: IngestRequest) -> Result<String> {
        ingest::queue(&self.orch, workspace_id, request)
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
        out.push_str("What the memory knows about this request (open an id with memory_get or memory_expand):\n");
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

impl EffectHandler for EffectRouter {
    async fn run(&self, effect: EffectRow, cancel: CancellationToken) -> Result<()> {
        match effect.kind {
            EffectKind::RunStart => self.runs.run(effect, cancel).await,
            EffectKind::MemoryIngest => {
                let id = effect.payload.get("ingestId").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                let ingestor = self.memory.ingestor();
                tokio::select! {
                    result = ingestor.ingest(&id) => result,
                    _ = cancel.cancelled() => bail!("stopped"),
                }
            }
            EffectKind::MemorySummarize => {
                let id = effect.payload.get("topicId").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                let ingestor = self.memory.ingestor();
                tokio::select! {
                    result = ingestor.summarize(&id) => result,
                    _ = cancel.cancelled() => bail!("stopped"),
                }
            }
        }
    }

    async fn recover(&self, effect: EffectRow) {
        match effect.kind {
            EffectKind::RunStart => self.runs.recover(effect).await,
            // Memory work can simply start again.
            EffectKind::MemoryIngest | EffectKind::MemorySummarize => self.memory.requeue(&effect),
        }
    }

    async fn give_up(&self, effect: EffectRow, error: String) {
        match effect.kind {
            EffectKind::RunStart => self.runs.give_up(effect, error).await,
            EffectKind::MemoryIngest => {
                if let Some(id) = effect.payload.get("ingestId").and_then(|v| v.as_str()) {
                    self.memory.ingestor().settle_failed(id, &error);
                }
            }
            EffectKind::MemorySummarize => {
                // Let the next entry queue a new rewrite.
                if let Some(id) = effect.payload.get("topicId").and_then(|v| v.as_str()) {
                    let _ = self.memory.orch.commit(|s| {
                        Ok(s.memory_node(id).map(|t| Commit::events(vec![DomainEvent::MemoryNodeUpserted { node: MemoryNode { summary_pending: false, ..t } }])))
                    });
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

/// An entry of the lexicon written by a view's AI: merged into the entity it names, if any.
pub fn note_entity(orch: &Orchestrator, workspace_id: &str, name: &str, kind: EntityKind, aliases: &[String], note: &str) -> Result<String> {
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
            n.created_by = MemoryAuthor::Ai;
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

/// Everything the memory page shows for a workspace.
pub fn snapshot(store: &Store, workspace_id: &str) -> serde_json::Value {
    let mut nodes: Vec<MemoryNode> = Vec::new();
    nodes.extend(store.memory_nodes(workspace_id, NodeKind::Fact, 500));
    nodes.extend(store.memory_nodes(workspace_id, NodeKind::Entity, 2000));
    nodes.extend(store.memory_nodes(workspace_id, NodeKind::Topic, 1000));
    nodes.extend(store.memory_nodes(workspace_id, NodeKind::Entry, 500));
    let edges = store.memory_all_edges(workspace_id, 10_000);
    json!({ "workspaceId": workspace_id, "nodes": nodes, "edges": edges })
}
