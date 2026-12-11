mod common;

use beseem_core::decide::{consolidation_lane, ReadModel};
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
    /// Never calls consolidation_done (it is stopped by the limits).
    endless: bool,
    /// Calls consolidation_done at this step (0 or 1: the first).
    done_at: usize,
    /// Each consolidation step: its prompt, the conversation it resumed and its model.
    steps: Vec<(String, Option<String>, String)>,
    /// Tool calls made on the first step, after memory_history and memory_deleted.
    calls: Vec<(&'static str, Value)>,
    /// Held: the step waits for it after its calls.
    hold: Option<Arc<tokio::sync::Mutex<()>>>,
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
                let (calls, hold) = {
                    let mut s = script.lock().unwrap();
                    (std::mem::take(&mut s.calls), s.hold.take())
                };
                for (name, args) in calls {
                    input.toolkit.call(name, args).await;
                }
                if let Some(hold) = hold {
                    let _waited = hold.lock().await;
                }
                let (changes, fail, stop) = {
                    let mut s = script.lock().unwrap();
                    s.seen = vec![input.prompt.clone(), history, deleted];
                    s.steps.push((input.prompt.clone(), input.resume_session_id.clone(), input.model.clone()));
                    // The changes are written on the first step.
                    let stop = !s.endless && s.steps.len() >= s.done_at;
                    (std::mem::take(&mut s.changes), s.fail, stop)
                };
                if !changes.is_empty() {
                    let out = input.toolkit.call("memory_write", json!({ "changes": changes })).await;
                    assert!(!out.is_error, "{}", out.text);
                }
                if fail {
                    let _ = tx.send(ProviderEvent::Failed(Message::raw("Simulated failure."))).await;
                    return;
                }
                if stop {
                    let out = input.toolkit.call("consolidation_done", json!({ "summary": "Merged the duplicates." })).await;
                    assert!(!out.is_error, "{}", out.text);
                }
                let _ = tx.send(ProviderEvent::Text { key: "t".into(), text: "Working…\nLooked at the clients.".into(), done: true }).await;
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
    let queued = h.app.memory.consolidate(&ws, false).unwrap();
    assert_eq!((queued.status, queued.trigger), (ConsolidationStatus::Queued, ConsolidationTrigger::Manual));
    assert_eq!(h.app.memory.consolidate(&ws, false).unwrap().id, queued.id, "asking again joins the one queued");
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
    h.app.memory.consolidate(&ws, false).unwrap();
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
    h.app.memory.consolidate(&ws, false).unwrap();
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
    assert_eq!(outbox(&h, "memory.consolidate"), vec![(consolidation_lane(&ws), "done".to_string())], "not retried by the worker");

    // The next one sees everything, its predecessor's partial work included.
    script.lock().unwrap().fail = false;
    script.lock().unwrap().changes = vec![];
    h.app.memory.consolidate(&ws, false).unwrap();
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
    h.app.memory.consolidate(&ws, false).unwrap();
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
async fn the_consolidation_runs_beside_the_ingestion() {
    let Setup { h, log, gate, .. } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    write(&agent_tools(&h, &ws), json!([{ "op": "create", "title": "Banque", "short": "Compte courant" }])).await;
    let held = gate.lock().await;
    h.app.memory.queue_ingest(&ws, note("Premier")).unwrap();
    wait_for(|| log.lock().unwrap().len() == 1).await;
    // A long consolidation does not keep what is handed over meanwhile from being filed:
    // it starts while the ingestion still works.
    let queued = h.app.memory.consolidate(&ws, false).unwrap();
    wait_for(|| log.lock().unwrap().len() == 2).await;
    assert_eq!(h.app.orch.read(|s| s.memory_consolidation(&queued.id)).unwrap().status, ConsolidationStatus::Running);
    drop(held);
    h.drain().await;
    h.app.memory.queue_ingest(&ws, note("Deuxième")).unwrap();
    h.drain().await;
    let kinds: Vec<ToolkitKind> = log.lock().unwrap().iter().map(|t| t.0).collect();
    assert_eq!(kinds, vec![ToolkitKind::Memory, ToolkitKind::Consolidation, ToolkitKind::Memory]);
    assert_eq!(outbox(&h, "memory.consolidate"), vec![(consolidation_lane(&ws), "done".to_string())]);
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
    let queued = h.app.memory.consolidate(&ws, false).unwrap();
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
    for name in [
        "memory_tree",
        "memory_search",
        "memory_get",
        "memory_write",
        "memory_entity",
        "memory_history",
        "memory_deleted",
        "consolidation_done",
        "connector_list",
        "connector_run",
        "source_list",
        "source_read",
    ] {
        assert!(names.contains(&name), "{name}");
    }
    assert!(!names.contains(&"memory_source_read") && !names.contains(&"memory_ingest"));
    for name in ["connector_save", "connector_try", "source_define", "source_remove", "service_request"] {
        assert!(!names.contains(&name), "{name}: the consolidation only reads connections");
    }
    let agent: Vec<&str> = beseem_server::tools::definitions(ToolkitKind::Memory).iter().map(|t| t.name).collect();
    assert!(!agent.contains(&"memory_history"), "the ingestion agent does not review");
    assert!(beseem_server::tools::all_tool_names().contains(&"memory_deleted"), "allowed for the CLI");
}

#[tokio::test]
async fn a_consolidation_goes_on_step_by_step_in_one_conversation_until_it_says_it_is_done() {
    let Setup { h, gate, script, .. } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let id = write(&tools, json!([{ "op": "create", "title": "Banque", "short": "Compte courant" }])).await[0].clone();
    script.lock().unwrap().done_at = 3;
    let held = gate.lock().await;
    let queued = h.app.memory.consolidate(&ws, false).unwrap();
    wait_for(|| h.app.orch.read(|s| s.memory_consolidation(&queued.id)).is_some_and(|c| c.turns == 1)).await;
    let running = h.app.orch.read(|s| s.memory_consolidation(&queued.id)).unwrap();
    assert_eq!((running.status, running.turns), (ConsolidationStatus::Running, 1), "the page shows the step");
    drop(held);
    h.drain().await;

    let steps = script.lock().unwrap().steps.clone();
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert!(steps[0].0.starts_with("# Consolidation") && steps[0].1.is_none());
    for (number, (prompt, resumed, _)) in steps.iter().enumerate().skip(1) {
        assert!(prompt.starts_with(&format!("continue: step {} of at most {}", number + 1, memory::consolidation::MAX_TURNS)), "{prompt}");
        assert!(prompt.contains(&format!("[{id}]")), "what remains is listed: {prompt}");
        assert!(resumed.is_some(), "the same conversation goes on");
    }
    let done = last(&h, &ws);
    assert_eq!((done.status, done.turns, done.capped), (ConsolidationStatus::Done, 3, false), "{done:?}");
    assert_eq!(done.summary, "Merged the duplicates.");
    assert_eq!(done.step, "Looked at the clients.");
    h.close().await;
}

#[tokio::test]
async fn a_consolidation_that_never_says_it_is_done_stops_at_the_step_limit() {
    let Setup { h, script, .. } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    write(&tools, json!([{ "op": "create", "title": "Banque", "short": "Compte courant" }])).await;
    script.lock().unwrap().endless = true;
    h.app.memory.consolidate(&ws, false).unwrap();
    h.drain().await;
    let steps = script.lock().unwrap().steps.len() as u32;
    assert_eq!(steps, memory::consolidation::MAX_TURNS);
    let done = last(&h, &ws);
    assert_eq!((done.status, done.turns, done.capped), (ConsolidationStatus::Done, memory::consolidation::MAX_TURNS, true), "{done:?}");
    assert_eq!(done.summary, "Looked at the clients.", "what it said last");
    assert!(script.lock().unwrap().steps.last().unwrap().0.contains("This is the last step"));
    h.close().await;
}

#[tokio::test]
async fn the_consolidation_uses_the_model_the_workspace_chose() {
    let Setup { h, script, .. } = scripted().await;
    let (ws, account) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    write(&tools, json!([{ "op": "create", "title": "Banque", "short": "Compte courant" }])).await;
    h.app.memory.consolidate(&ws, false).unwrap();
    h.drain().await;
    let default_model = script.lock().unwrap().steps[0].2.clone();
    assert_ne!(default_model, "claude-opus-chosen");

    // An account the workspace does not have is refused.
    let refused = h.dispatch(json!({ "type": "workspace.setMemoryModels", "workspaceId": ws, "consolidationModel": { "accountId": "acc-other", "model": "x" } }));
    assert!(!refused.ok);
    let chosen = h.dispatch(json!({ "type": "workspace.setMemoryModels", "workspaceId": ws, "consolidationModel": { "accountId": account, "model": "claude-opus-chosen" } }));
    assert!(chosen.ok, "{chosen:?}");
    let workspace = h.app.orch.read(|s| s.workspace(&ws)).unwrap();
    assert_eq!(workspace.consolidation_model.as_ref().map(|m| m.model.as_str()), Some("claude-opus-chosen"));
    assert!(workspace.ingest_model.is_none(), "the ingestion keeps the fast model");
    write(&tools, json!([{ "op": "create", "title": "Fournisseurs", "short": "Nos fournisseurs" }])).await;
    script.lock().unwrap().steps.clear();
    h.app.memory.consolidate(&ws, false).unwrap();
    h.drain().await;
    assert_eq!(script.lock().unwrap().steps[0].2, "claude-opus-chosen");
    assert_eq!(last(&h, &ws).model, "claude-opus-chosen");

    // Back to the default.
    assert!(h.dispatch(json!({ "type": "workspace.setMemoryModels", "workspaceId": ws })).ok);
    assert!(h.app.orch.read(|s| s.workspace(&ws)).unwrap().consolidation_model.is_none());
    h.close().await;
}

#[tokio::test]
async fn the_consolidation_merges_through_its_tools_and_reads_connections_without_writing() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let ids = write(
        &tools,
        json!([
            { "op": "create", "temp_id": "a", "title": "Arcadia", "short": "Client" },
            { "op": "create", "temp_id": "b", "title": "Arcadia SA", "short": "Doublon" },
            { "op": "create", "parent": "b", "title": "Contrat", "short": "Signé" },
        ]),
    )
    .await;
    let script = "connector({ name: 'Portail', start: 'https://portail.exemple.fr/', hosts: ['portail.exemple.fr'], \
                  actions: { invoices: { kind: 'read', label: 'Factures', description: 'x', run() { return []; } }, \
                             pay: { kind: 'write', label: 'Payer', description: 'y', run() { return true; } } } })";
    let saved = h
        .app
        .connectors
        .save(beseem_server::connectors::service::SaveRequest { connector_id: Some("portal".into()), view_id: None, workspace_id: ws.clone(), login_id: None, script: script.into(), author: "user".into() })
        .unwrap();
    h.app.connectors.set_paused(&saved.id, true).unwrap();
    // A running consolidation record, as the worker would have it.
    let queued = h.app.memory.consolidate(&ws, false).unwrap();
    h.app
        .orch
        .commit(|s| {
            let record = s.memory_consolidation(&queued.id).unwrap();
            Ok(Some(beseem_server::orchestrator::Commit::events(vec![DomainEvent::MemoryConsolidationUpserted {
                consolidation: MemoryConsolidation { status: ConsolidationStatus::Running, ..record },
            }])))
        })
        .unwrap();
    let consolidation = ViewToolkit::for_consolidation(h.app.orch.clone(), &ws, beseem_server::tools::ConsolidationScope { id: queued.id.clone(), through_seq: 0 })
        .with_connectors(h.app.connectors.clone());

    let listed = consolidation.call("connector_list", json!({})).await;
    assert!(!listed.is_error && listed.text.contains("invoices") && !listed.text.contains("\"pay\""), "{}", listed.text);
    let write_refused = consolidation.call("connector_run", json!({ "id": "portal", "action": "pay" })).await;
    assert!(write_refused.is_error && write_refused.text.contains("only reads"), "{}", write_refused.text);
    let read = consolidation.call("connector_run", json!({ "id": "portal", "action": "invoices" })).await;
    assert!(!read.is_error && read.text.contains("paused"), "a read goes to the connection (paused here): {}", read.text);
    assert!(!consolidation.call("source_list", json!({})).await.is_error);

    let merged = consolidation
        .call("memory_write", json!({ "changes": [{ "op": "merge", "into": ids[0], "merge": [ids[1]], "title": "Arcadia SA", "short": "Client, aussi « Arcadia SA »" }] }))
        .await;
    assert!(!merged.is_error && merged.text.contains("merged"), "{}", merged.text);
    assert_eq!(node(&h, &ids[2]).unwrap().parent_id.as_deref(), Some(ids[0].as_str()));
    assert!(node(&h, &ids[1]).unwrap().deleted_at.is_some());
    let history = h.app.orch.read(|s| s.memory_history(&ids[1]));
    let last_change = history.last().unwrap();
    assert_eq!((last_change.op, last_change.target.as_deref()), (ChangeOp::Delete, Some(ids[0].as_str())));
    let done = consolidation.call("consolidation_done", json!({ "summary": "Fusionné Arcadia." })).await;
    assert!(!done.is_error);
    assert_eq!(consolidation.consolidation_summary().as_deref(), Some("Fusionné Arcadia."));
    assert!(consolidation.looked_at().contains(&ids[1]), "what it touched is known");

    // The user merges too, through the same command: refused into a merged (deleted) node.
    let more = write(&tools, json!([{ "op": "create", "title": "Arcadia (bis)", "short": "Encore" }])).await;
    let refused = h.dispatch(json!({ "type": "memory.node.merge", "workspaceId": ws, "nodeId": ids[1], "mergedIds": [more[0]], "title": "x", "short": "x" }));
    assert!(!refused.ok);
    let merged = h.dispatch(json!({ "type": "memory.node.merge", "workspaceId": ws, "nodeId": ids[0], "mergedIds": [more[0]], "title": "Arcadia SA", "short": "Client" }));
    assert!(merged.ok, "{merged:?}");
    let change = h.app.orch.read(|s| s.memory_history(&ids[0])).into_iter().rev().find(|c| c.op == ChangeOp::Merge).unwrap();
    assert_eq!((change.by, change.target.as_deref()), (MemoryAuthor::User, Some(more[0].as_str())));
    h.close().await;
}

#[tokio::test]
async fn a_consolidation_shows_what_it_does_live_and_forgets_it_at_the_end() {
    use futures::StreamExt;
    use tokio_tungstenite::tungstenite::Message as Frame;
    let Setup { h, script, .. } = scripted().await;
    let server = beseem_server::serve(
        h.app.clone(),
        beseem_server::ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None },
    )
    .await
    .unwrap();
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let ids = write(
        &tools,
        json!([
            { "op": "create", "title": "Revolut Business", "short": "Banque" },
            { "op": "create", "title": "Revolut", "short": "Doublon" },
            { "op": "create", "title": "Arcadia", "short": "Client" },
        ]),
    )
    .await;
    let hold = Arc::new(tokio::sync::Mutex::new(()));
    {
        let mut s = script.lock().unwrap();
        s.calls = vec![
            ("memory_search", json!({ "keywords": ["revolut", "paiement"] })),
            ("memory_get", json!({ "ids": [ids[0]] })),
            ("memory_get", json!({ "ids": [ids[0], ids[1], ids[2]] })),
            ("memory_write", json!({ "changes": [{ "op": "merge", "into": ids[0], "merge": [ids[1]], "title": "Revolut Business", "short": "Banque" }] })),
            ("memory_write", json!({ "changes": [{ "op": "update", "id": ids[0], "short": "Banque pro" }, { "op": "update", "id": ids[2], "short": "Client industriel" }] })),
            // Refused: it counts as a call, for nothing else.
            ("memory_write", json!({ "changes": [{ "op": "update", "id": "missing", "short": "x" }] })),
        ];
        s.hold = Some(hold.clone());
    }
    let url = format!("{}/ws?token={}", server.url.replace("http", "ws"), server.token);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let held = hold.lock().await;
    let queued = h.app.memory.consolidate(&ws, false).unwrap();
    let live = || h.app.orch.consolidation_activity().get(&queued.id);
    // memory_history, memory_deleted and the six calls above.
    wait_for(|| live().is_some_and(|a| a.calls == 8)).await;
    let a = live().unwrap();
    assert_eq!((a.workspace_id.as_str(), a.turn, a.max_turns), (ws.as_str(), 1, memory::consolidation::MAX_TURNS));
    assert_eq!((a.reads, a.writes, a.merged, a.searches, a.checks), (4, 3, 1, 1, 0), "{a:?}");
    assert!(a.idle_since.is_some(), "no call runs: it waits for the model");
    assert_eq!(a.recent.len(), 8);
    let by_tool = |tool: &str| a.recent.iter().filter(|x| x.tool == tool).cloned().collect::<Vec<_>>();
    let newest = &a.recent[0];
    assert!(newest.tool == "memory_write" && newest.failed && newest.finished_at.is_some(), "newest first, refused: {newest:?}");
    assert_eq!(by_tool("memory_search")[0].keywords, vec!["revolut", "paiement"]);
    let gets = by_tool("memory_get");
    assert_eq!((gets[1].titles.clone(), gets[1].count), (vec!["Revolut Business".to_string()], 1));
    assert_eq!((gets[0].titles.len(), gets[0].count), (3, 3));
    let writes = by_tool("memory_write");
    let merge = &writes[2];
    assert_eq!((merge.op.as_deref(), merge.titles.clone(), merge.target.as_deref()), (Some("merge"), vec!["Revolut".to_string()], Some("Revolut Business")));
    let update = &writes[1];
    assert_eq!((update.op.as_deref(), update.count, update.titles.clone()), (Some("update"), 2, vec!["Revolut Business".to_string(), "Arcadia".to_string()]));
    assert!(!update.failed);
    assert!(by_tool("memory_history")[0].finished_at.is_some());

    // A page opened meanwhile gets it with the snapshot.
    let snapshot = memory::live_snapshot(&h.app.orch, &ws);
    let activity = &snapshot["consolidation"]["activity"];
    assert_eq!((activity["consolidationId"].as_str(), activity["calls"].as_u64()), (Some(queued.id.as_str()), Some(8)), "{activity}");
    assert_eq!(activity["recent"][0]["tool"], "memory_write");

    // Clients get it pushed, throttled, the latest state last.
    let mut pushed: Vec<Value> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    while let Ok(Some(Ok(Frame::Text(t)))) = tokio::time::timeout_at(deadline, socket.next()).await {
        let frame: Value = serde_json::from_str(&t).unwrap();
        if frame["kind"] == "consolidation_activity" {
            pushed.push(frame["activity"].clone());
        }
    }
    assert!(!pushed.is_empty() && pushed.len() <= 4, "throttled: {pushed:?}");
    let last_push = pushed.last().unwrap();
    assert_eq!((last_push["workspaceId"].as_str(), last_push["calls"].as_u64()), (Some(ws.as_str()), Some(8)), "{last_push}");

    // Once it ended, it is forgotten.
    drop(held);
    h.drain().await;
    assert_eq!(last(&h, &ws).status, ConsolidationStatus::Done);
    assert!(live().is_none());
    assert!(memory::live_snapshot(&h.app.orch, &ws)["consolidation"]["activity"].is_null());
    server.shutdown.cancel();
    h.close().await;
}

/// The ids of the likely missing links found: (node, target).
fn candidates(h: &Harness, ws: &str) -> Vec<(String, String)> {
    h.app.orch.read(|s| memory::links::missing_links(s, ws)).into_iter().map(|c| (c.node_id, c.target.id)).collect()
}

#[tokio::test]
async fn missing_links_are_found_by_name_and_settled_links_are_not_proposed_again() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let ids = write(
        &tools,
        json!([
            { "op": "create", "temp_id": "p", "title": "Projets", "short": "Les projets" },
            { "op": "create", "temp_id": "m", "parent": "p", "title": "Mock", "short": "Le projet Mock pour Acme" },
            { "op": "create", "parent": "m", "title": "Réunions Mock", "short": "Les réunions du projet Mock" },
            { "op": "create", "temp_id": "o", "title": "Outils logiciels", "short": "Les outils" },
            { "op": "create", "parent": "o", "title": "Outils Atlassian (mock)", "short": "Jira et Confluence pour le projet" },
            { "op": "create", "parent": "o", "title": "Divers", "short": "Les projets en cours" },
        ]),
    )
    .await;
    let (mock, meetings, atlassian) = (ids[1].clone(), ids[2].clone(), ids[4].clone());
    let entity = tools.call("memory_entity", json!({ "name": "Mock", "kind": "project", "aliases": ["Projet Mock"] })).await.text;
    let entity = entity.split('[').nth(1).unwrap().split(']').next().unwrap().to_string();

    let found = candidates(&h, &ws);
    assert!(found.contains(&(atlassian.clone(), mock.clone())), "{found:?}");
    assert!(found.contains(&(mock.clone(), entity.clone())), "the subject is linked to its lexicon entry: {found:?}");
    assert!(!found.iter().any(|(n, t)| n == &meetings && t == &mock), "filed under it already: {found:?}");
    assert!(!found.iter().any(|(_, t)| t == &ids[0] || t == &ids[3] || t == &ids[5]), "areas and generic titles are not names: {found:?}");
    let prompt = h.app.orch.read(|s| memory::consolidation::prompt(s, &ws, 0, false));
    let section = prompt.split("## Likely missing links").nth(1).unwrap();
    assert!(section.contains(&format!("[{atlassian}] Outils Atlassian (mock) (in: Outils logiciels) → [{mock}] Mock (Projets › Mock)")), "{section}");

    // Linked: not proposed again, and the tree shows the link.
    write(&tools, json!([{ "op": "link", "from": atlassian, "to": mock, "label": "outils du projet" }])).await;
    assert!(!candidates(&h, &ws).iter().any(|(n, t)| n == &atlassian && t == &mock));
    let tree = h.app.orch.read(|s| memory::retrieval::render_tree(s, &ws, &[], 3));
    assert!(tree.contains(&format!("↔ [{mock}] Projets › Mock (outils du projet)")), "{tree}");
    // Dismissed: not proposed again either, and no longer shown as a link.
    write(&tools, json!([{ "op": "dismiss_link", "from": atlassian, "to": mock }])).await;
    assert!(!candidates(&h, &ws).iter().any(|(n, t)| n == &atlassian && t == &mock));
    let tree = h.app.orch.read(|s| memory::retrieval::render_tree(s, &ws, &[], 3));
    assert!(!tree.contains("↔"), "{tree}");
    let edge = h.app.orch.read(|s| s.memory_edges(&atlassian)).pop().unwrap();
    assert_eq!(edge.status, EdgeStatus::Rejected);
    // Linking the subject to its entry covers the nodes filed under it.
    write(&tools, json!([{ "op": "link", "from": mock, "to": entity, "label": "projet" }])).await;
    let found = candidates(&h, &ws);
    assert!(!found.iter().any(|(_, t)| t == &entity), "{found:?}");
    h.close().await;
}

#[tokio::test]
async fn a_full_review_walks_the_whole_tree_and_the_ingestion_is_told_the_subjects_an_item_names() {
    let Setup { h, log, script, .. } = scripted().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let ids = write(
        &tools,
        json!([
            { "op": "create", "temp_id": "p", "title": "Projets", "short": "Les projets" },
            { "op": "create", "parent": "p", "title": "Mock", "short": "Le projet Mock" },
        ]),
    )
    .await;
    // Nothing changed since: a full review still runs.
    h.app.memory.consolidate(&ws, false).unwrap();
    h.drain().await;
    let steps = script.lock().unwrap().steps.len();
    let queued = h.app.memory.consolidate(&ws, true).unwrap();
    assert!(queued.full);
    h.drain().await;
    let prompt = script.lock().unwrap().steps[steps..].first().map(|s| s.0.clone()).expect("a full review ran");
    assert!(prompt.contains("— full review") && prompt.contains(&format!("- [{}] Projets (1 nodes below)", ids[0])), "{prompt}");
    let looked_at = std::collections::HashSet::from([ids[0].clone()]);
    let next = h.app.orch.read(|s| memory::consolidation::continue_prompt(s, &ws, 0, 1, Duration::from_secs(3000), &looked_at, true));
    assert!(next.contains("of the 2 nodes of the tree, 1 are not looked at yet") && next.contains(&format!("- [{}] Projets › Mock", ids[1])), "{next}");

    h.app.memory.queue_ingest(&ws, note("Réunion sur le projet Mock jeudi")).unwrap();
    h.drain().await;
    let turns = log.lock().unwrap().clone();
    let (_, prompt, _) = turns.iter().rev().find(|(k, _, _)| *k == ToolkitKind::Memory).unwrap();
    assert!(prompt.contains(&format!("this item mentions these subjects of the tree: [{}] Projets › Mock.", ids[1])), "{prompt}");
    h.close().await;
}
