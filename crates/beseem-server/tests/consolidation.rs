mod common;

use beseem_core::decide::{memory_lane, ReadModel};
use beseem_core::rpc::ModelOption;
use beseem_core::*;
use beseem_server::memory;
use beseem_server::providers::{Adapters, ProviderAdapter, ProviderEvent, TurnInput};
use beseem_server::tools::{MemoryScope, ToolkitKind, ViewToolkit};
use chrono::TimeZone;
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

fn note(content: &str) -> IngestRequest {
    IngestRequest { content: content.into(), source: None, occurred_at: None, topic_id: None, entities: vec![] }
}

fn agent_tools(h: &Harness, ws: &str) -> ViewToolkit {
    ViewToolkit::for_memory(h.app.orch.clone(), MemoryScope { workspace_id: ws.into(), items: HashMap::new() })
}

async fn write(tools: &ViewToolkit, changes: Value) -> Vec<String> {
    let out = tools.call("memory_write", json!({ "changes": changes })).await;
    assert!(!out.is_error, "{}", out.text);
    out.text.lines().filter_map(|l| l.strip_prefix("- created [")).map(|l| l.split(']').next().unwrap().to_string()).collect()
}

fn node(h: &Harness, id: &str) -> Option<MemoryNode> {
    h.app.orch.read(|s| s.memory_node(id))
}

/// Lanes and statuses of the outbox effects of a kind.
fn outbox(h: &Harness, kind: &str) -> Vec<(String, String)> {
    let conn = h.app.orch.db().lock();
    let mut stmt = conn.prepare("SELECT lane, status FROM outbox WHERE kind = ?1 ORDER BY id").unwrap();
    let rows = stmt.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.collect::<Result<Vec<_>, _>>().unwrap()
}

fn last(h: &Harness, ws: &str) -> MemoryConsolidation {
    h.app.orch.read(|s| s.memory_consolidation_last(ws, false)).expect("a consolidation ended")
}

/// What the scripted consolidation does on its turn.
#[derive(Default)]
struct Script {
    changes: Vec<Value>,
    fail: bool,
    /// What memory_history and memory_deleted returned, and the prompt.
    seen: Vec<String>,
}

/// Records every turn (kind, prompt) when it starts; turns then wait for `gate`.
/// Ingestion turns file items like the simulated agent; consolidation turns follow
/// `script`.
struct Scripted {
    log: Arc<Mutex<Vec<(ToolkitKind, String, Option<String>)>>>,
    gate: Arc<tokio::sync::Mutex<()>>,
    script: Arc<Mutex<Script>>,
}

impl ProviderAdapter for Scripted {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Claude
    }
    fn models(&self, _: &Account) -> Vec<ModelOption> {
        vec![]
    }
    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(8);
        let number = {
            let mut log = self.log.lock().unwrap();
            log.push((input.toolkit.kind(), input.prompt.clone(), input.resume_session_id.clone()));
            log.len()
        };
        let (gate, script) = (self.gate.clone(), self.script.clone());
        tokio::spawn(async move {
            let _open = gate.lock().await;
            let session = input.resume_session_id.clone().unwrap_or_else(|| format!("s{number}"));
            let _ = tx.send(ProviderEvent::Session(session)).await;
            if input.toolkit.kind() == ToolkitKind::Consolidation {
                let history = input.toolkit.call("memory_history", json!({})).await.text;
                let deleted = input.toolkit.call("memory_deleted", json!({})).await.text;
                let (changes, fail) = {
                    let mut s = script.lock().unwrap();
                    s.seen = vec![input.prompt.clone(), history, deleted];
                    (s.changes.clone(), s.fail)
                };
                if !changes.is_empty() {
                    let out = input.toolkit.call("memory_write", json!({ "changes": changes })).await;
                    assert!(!out.is_error, "{}", out.text);
                }
                if fail {
                    let _ = tx.send(ProviderEvent::Failed(Message::raw("Simulated failure."))).await;
                    return;
                }
                let _ = tx.send(ProviderEvent::Text { key: "t".into(), text: "Working…\nMerged the duplicates.".into(), done: true }).await;
            } else {
                let text = beseem_server::providers::fake_memory_turn(&input.toolkit, &input.prompt).await;
                let _ = tx.send(ProviderEvent::Text { key: "t".into(), text, done: true }).await;
            }
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}

struct Setup {
    h: Harness,
    log: Arc<Mutex<Vec<(ToolkitKind, String, Option<String>)>>>,
    gate: Arc<tokio::sync::Mutex<()>>,
    script: Arc<Mutex<Script>>,
}

async fn scripted() -> Setup {
    let log = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(tokio::sync::Mutex::new(()));
    let script = Arc::new(Mutex::new(Script::default()));
    let adapter: Arc<dyn ProviderAdapter> = Arc::new(Scripted { log: log.clone(), gate: gate.clone(), script: script.clone() });
    let adapters: Adapters = HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]);
    Setup { h: harness_with(Some(adapters)).await, log, gate, script }
}

#[tokio::test]
async fn a_consolidation_reviews_what_changed_since_the_last_one_and_settles_it() {
    let Setup { h, log, gate, script } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let ids = write(
        &tools,
        json!([
            { "op": "create", "temp_id": "c", "title": "Clients", "short": "Nos clients" },
            { "op": "create", "parent": "c", "title": "Arcadia", "short": "Client industriel" },
            { "op": "create", "parent": "c", "title": "Arcadia SA", "short": "Doublon d'Arcadia" },
        ]),
    )
    .await;
    let (clients, arcadia, twin) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
    // The ingestion agent has a conversation going.
    h.app.memory.queue_ingest(&ws, note("Arcadia paie à 60 jours")).unwrap();
    h.drain().await;
    assert!(h.app.orch.read(|s| s.memory_session(&ws)).is_some());
    let filed = h.app.orch.read(|s| s.memory_nodes(&ws, NodeKind::Topic, 10)).into_iter().find(|n| n.title.starts_with("Arcadia paie")).unwrap();

    // The consolidation merges the twin into Arcadia.
    script.lock().unwrap().changes = vec![
        json!({ "op": "update", "id": arcadia, "short": "Client industriel, aussi « Arcadia SA »", "sources_from": [twin] }),
        json!({ "op": "delete", "id": twin, "reason": format!("merged into [{arcadia}]") }),
    ];
    let held = gate.lock().await;
    let queued = h.app.memory.consolidate(&ws).unwrap();
    assert_eq!((queued.status, queued.trigger), (ConsolidationStatus::Queued, ConsolidationTrigger::Manual));
    assert_eq!(h.app.memory.consolidate(&ws).unwrap().id, queued.id, "asking again joins the one queued");
    wait_for(|| log.lock().unwrap().len() == 2).await;
    // A change made while it works waits for the next one.
    let user_edit = json!({ "type": "memory.node.edit", "workspaceId": ws, "nodeId": clients, "title": "Clients", "short": "Nos clients actifs", "body": "" });
    assert!(h.dispatch(user_edit).ok);
    drop(held);
    h.drain().await;

    let seen = script.lock().unwrap().seen.clone();
    let (prompt, history, deleted) = (&seen[0], &seen[1], &seen[2]);
    assert!(prompt.starts_with("# Consolidation") && prompt.contains("Last consolidation: never"), "{prompt}");
    for id in [&clients, &arcadia, &twin, &filed.id] {
        assert!(history.contains(&format!("[{id}]")), "{id} in {history}");
    }
    assert!(!history.contains("Nos clients actifs") && !history.contains("by the user"), "cut at the start: {history}");
    assert_eq!(deleted, "No deleted node is waiting.");

    let done = last(&h, &ws);
    assert_eq!(done.status, ConsolidationStatus::Done, "{:?}", done.error);
    assert_eq!(done.summary, "Merged the duplicates.");
    assert_eq!((done.reviewed, done.changed, done.purged), (4, 2, 0), "{done:?}");
    assert_eq!(h.app.orch.read(|s| s.memory_session(&ws)), None, "the ingestion starts a new conversation");
    // Reviewed changes are gone; its own stay visible but are not pending; the user's
    // edit made meanwhile still waits.
    let arcadia_history = h.app.orch.read(|s| s.memory_history_entries(&arcadia));
    assert_eq!(arcadia_history.len(), 1);
    assert!(arcadia_history[0].reviewed && arcadia_history[0].change.by == MemoryAuthor::Consolidation);
    assert_eq!(node(&h, &arcadia).unwrap().changes, 0);
    assert_eq!(node(&h, &clients).unwrap().changes, 1);
    assert_eq!(node(&h, &filed.id).unwrap().changes, 0);
    assert_eq!(h.app.orch.read(|s| s.memory_pending_summary(&ws)).0, 1);
    assert!(node(&h, &twin).unwrap().deleted_at.is_some(), "its own deletion waits one more consolidation");
    let snapshot = h.app.orch.read(|s| memory::snapshot(s, &ws));
    assert_eq!(snapshot["consolidation"]["last"]["id"], json!(done.id));
    assert!(snapshot["consolidation"]["current"].is_null());

    // The next one sees the user's edit and its predecessor's deletion, not the rest.
    script.lock().unwrap().changes = vec![];
    h.app.memory.consolidate(&ws).unwrap();
    h.drain().await;
    let seen = script.lock().unwrap().seen.clone();
    assert!(seen[1].contains(&format!("[{clients}]")) && seen[1].contains("by the user"), "{}", seen[1]);
    assert!(!seen[1].contains(&format!("[{arcadia}]")), "{}", seen[1]);
    assert!(seen[2].contains(&format!("[{twin}]")) && seen[2].contains("by the consolidation"), "{}", seen[2]);
    let second = last(&h, &ws);
    assert_eq!((second.status, second.reviewed, second.purged), (ConsolidationStatus::Done, 1, 1));
    assert!(node(&h, &twin).is_none(), "confirmed: removed for good");
    assert!(second.queued_at > done.queued_at);

    // The next ingestion starts a new conversation, with the tree as it is.
    h.app.memory.queue_ingest(&ws, note("Arcadia change d'adresse")).unwrap();
    h.drain().await;
    let turns = log.lock().unwrap().clone();
    let (kind, prompt, resumed) = turns.last().unwrap();
    assert!(*kind == ToolkitKind::Memory && resumed.is_none() && prompt.starts_with("# The memory tree now"));
    h.close().await;
}

#[tokio::test]
async fn a_failed_consolidation_keeps_the_history_for_the_next() {
    let Setup { h, script, .. } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let id = write(&tools, json!([{ "op": "create", "title": "Banque", "short": "Compte courant" }])).await[0].clone();
    {
        let mut s = script.lock().unwrap();
        s.fail = true;
        s.changes = vec![json!({ "op": "update", "id": id, "title": "Banque principale" })];
    }
    h.app.memory.consolidate(&ws).unwrap();
    h.drain().await;
    let failed = last(&h, &ws);
    assert_eq!(failed.status, ConsolidationStatus::Failed);
    assert!(failed.error.as_deref().unwrap().contains("Simulated failure"));
    assert_eq!(failed.changed, 1, "what it did before failing is counted");
    let history = h.app.orch.read(|s| s.memory_history_entries(&id));
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|e| !e.reviewed));
    assert_eq!(node(&h, &id).unwrap().changes, 1, "its own change is not pending");
    assert_eq!(h.app.orch.read(|s| s.memory_pending_summary(&ws)).0, 1);
    assert_eq!(outbox(&h, "memory.consolidate"), vec![(memory_lane(&ws), "done".to_string())], "not retried by the worker");

    // The next one sees everything, its predecessor's partial work included.
    script.lock().unwrap().fail = false;
    script.lock().unwrap().changes = vec![];
    h.app.memory.consolidate(&ws).unwrap();
    h.drain().await;
    let history_seen = script.lock().unwrap().seen[1].clone();
    assert!(history_seen.contains("created by the ingestion agent") && history_seen.contains("edited by the consolidation"), "{history_seen}");
    assert_eq!(last(&h, &ws).status, ConsolidationStatus::Done);
    assert!(h.app.orch.read(|s| s.memory_history_entries(&id)).is_empty());
    h.close().await;
}

#[tokio::test]
async fn the_daily_consolidation_runs_once_a_day_when_something_changed() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tomorrow = chrono::Local::now().date_naive().succ_opt().unwrap().and_hms_opt(10, 0, 0).unwrap();
    let tomorrow = chrono::Local.from_local_datetime(&tomorrow).earliest().unwrap();
    assert_eq!(h.app.memory.schedule_consolidations(tomorrow), 0, "nothing changed");

    let tools = agent_tools(&h, &ws);
    write(&tools, json!([{ "op": "create", "title": "banque", "short": "Compte courant" }])).await;
    assert_eq!(h.app.memory.schedule_consolidations(chrono::Local::now()), 0, "changed after today's slot: tomorrow");
    assert_eq!(h.app.memory.schedule_consolidations(tomorrow), 1);
    assert_eq!(h.app.memory.schedule_consolidations(tomorrow), 0, "one at a time");
    h.drain().await;
    let done = last(&h, &ws);
    assert_eq!((done.status, done.trigger), (ConsolidationStatus::Done, ConsolidationTrigger::Daily));
    assert_eq!(done.summary, "Restored 0 deleted nodes, tidied 1 titles.", "the simulated consolidation ran");
    assert_eq!(h.app.memory.schedule_consolidations(tomorrow), 0, "done for the day, nothing left");

    // A change after it: the next day.
    write(&tools, json!([{ "op": "create", "title": "Fournisseurs", "short": "Nos fournisseurs" }])).await;
    let day_after = tomorrow + chrono::Duration::days(1);
    assert_eq!(h.app.memory.schedule_consolidations(day_after), 1);
    h.close().await;
}

#[tokio::test]
async fn the_simulated_consolidation_restores_a_mistaken_deletion_and_confirms_the_others() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let ids = write(
        &tools,
        json!([
            { "op": "create", "temp_id": "p", "title": "Projets", "short": "Projets en cours" },
            { "op": "create", "parent": "p", "title": "site web", "short": "Refonte du site" },
            { "op": "create", "title": "Vieux salon", "short": "Salon 2019" },
        ]),
    )
    .await;
    let (projects, site, fair) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
    write(&tools, json!([{ "op": "delete", "id": projects, "reason": "doublon, supprimé par erreur" }])).await;
    write(&tools, json!([{ "op": "delete", "id": fair, "reason": "obsolète" }])).await;
    h.app.memory.consolidate(&ws).unwrap();
    h.drain().await;

    let done = last(&h, &ws);
    assert_eq!((done.status, done.restored, done.purged), (ConsolidationStatus::Done, 2, 1), "{done:?}");
    assert!(node(&h, &projects).unwrap().deleted_at.is_none(), "restored with its child");
    assert_eq!(node(&h, &site).unwrap().deleted_at, None);
    assert_eq!(node(&h, &site).unwrap().title, "Site web", "tidied");
    assert!(node(&h, &fair).is_none(), "the confirmed deletion is gone for good");
    let history = h.app.orch.read(|s| s.memory_history_entries(&projects));
    assert_eq!(history.iter().map(|e| (e.change.op, e.change.by, e.reviewed)).collect::<Vec<_>>(), vec![(
        ChangeOp::Restore,
        MemoryAuthor::Consolidation,
        true
    )]);
    h.close().await;
}

#[tokio::test]
async fn the_consolidation_waits_for_the_ingestion_on_the_same_lane() {
    let Setup { h, log, gate, .. } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let held = gate.lock().await;
    h.app.memory.queue_ingest(&ws, note("Premier")).unwrap();
    wait_for(|| log.lock().unwrap().len() == 1).await;
    let queued = h.app.memory.consolidate(&ws).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log.lock().unwrap().len(), 1, "nothing else runs while the ingestion works");
    assert_eq!(h.app.orch.read(|s| s.memory_consolidation(&queued.id)).unwrap().status, ConsolidationStatus::Queued);
    drop(held);
    h.drain().await;
    h.app.memory.queue_ingest(&ws, note("Deuxième")).unwrap();
    h.drain().await;
    let kinds: Vec<ToolkitKind> = log.lock().unwrap().iter().map(|t| t.0).collect();
    assert_eq!(kinds, vec![ToolkitKind::Memory, ToolkitKind::Consolidation, ToolkitKind::Memory], "in the lane's order");
    assert_eq!(outbox(&h, "memory.consolidate"), vec![(memory_lane(&ws), "done".to_string())]);
    assert!(log.lock().unwrap()[2].2.is_none(), "the ingestion after it starts a new conversation");
    h.close().await;
}

#[tokio::test]
async fn clearing_the_memory_stops_a_consolidation() {
    let Setup { h, log, gate, script } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let id = write(&tools, json!([{ "op": "create", "title": "Banque", "short": "Compte courant" }])).await[0].clone();
    script.lock().unwrap().changes = vec![];
    let held = gate.lock().await;
    let queued = h.app.memory.consolidate(&ws).unwrap();
    wait_for(|| log.lock().unwrap().len() == 1).await;
    assert!(h.dispatch(json!({ "type": "memory.clear", "workspaceId": ws })).ok);
    let refused = ViewToolkit::for_consolidation(
        h.app.orch.clone(),
        &ws,
        beseem_server::tools::ConsolidationScope { id: queued.id.clone(), through_seq: 0 },
    )
    .call("memory_write", json!({ "changes": [{ "op": "create", "title": "x", "short": "x" }] }))
    .await;
    assert!(refused.is_error && refused.text.contains("cleared"), "{}", refused.text);
    drop(held);
    h.drain().await;
    let ended = h.app.orch.read(|s| s.memory_consolidation(&queued.id)).unwrap();
    assert_eq!(ended.status, ConsolidationStatus::Failed);
    assert!(node(&h, &id).is_none());
    h.close().await;
}

#[test]
fn the_consolidation_reads_the_history_and_writes_the_tree() {
    let names: Vec<&str> = beseem_server::tools::definitions(ToolkitKind::Consolidation).iter().map(|t| t.name).collect();
    for name in ["memory_tree", "memory_search", "memory_get", "memory_write", "memory_entity", "memory_history", "memory_deleted"] {
        assert!(names.contains(&name), "{name}");
    }
    assert!(!names.contains(&"memory_source_read") && !names.contains(&"memory_ingest"));
    let agent: Vec<&str> = beseem_server::tools::definitions(ToolkitKind::Memory).iter().map(|t| t.name).collect();
    assert!(!agent.contains(&"memory_history"), "the ingestion agent does not review");
    assert!(beseem_server::tools::all_tool_names().contains(&"memory_deleted"), "allowed for the CLI");
}
