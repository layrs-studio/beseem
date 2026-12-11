mod common;

use beseem_core::decide::{ReadModel, Write};
use beseem_core::rpc::ModelOption;
use beseem_core::*;
use beseem_server::memory::{self, agent, retrieval};
use beseem_server::orchestrator::Commit;
use beseem_server::providers::{Adapters, ProviderAdapter, ProviderEvent, TurnInput};
use beseem_server::tools::{MemoryScope, ToolkitKind, ViewToolkit};
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn email(reference: &str, content: &str) -> IngestRequest {
    IngestRequest {
        content: content.into(),
        source: Some(SourceRef { kind: "email".into(), reference: reference.into(), url: None, thread_key: Some("t1".into()) }),
        occurred_at: Some("2026-11-24".into()),
        topic_id: None,
        entities: vec![],
    }
}

fn note(content: &str) -> IngestRequest {
    IngestRequest { content: content.into(), source: None, occurred_at: None, topic_id: None, entities: vec![] }
}

fn topics(h: &Harness, ws: &str) -> Vec<MemoryNode> {
    h.app.orch.read(|s| s.memory_nodes(ws, NodeKind::Topic, 1000))
}

fn statuses(h: &Harness) -> Vec<String> {
    let conn = h.app.orch.db().lock();
    let mut stmt = conn.prepare("SELECT status FROM memory_ingests ORDER BY created_at").unwrap();
    let rows = stmt.query_map([], |r| r.get(0)).unwrap();
    rows.collect::<Result<Vec<String>, _>>().unwrap()
}

/// The agent's tools on a workspace, outside any batch.
fn agent_tools(h: &Harness, ws: &str) -> ViewToolkit {
    ViewToolkit::for_memory(h.app.orch.clone(), MemoryScope { workspace_id: ws.into(), items: HashMap::new() })
}

async fn call(tools: &ViewToolkit, name: &str, args: Value) -> String {
    let out = tools.call(name, args).await;
    assert!(!out.is_error, "{name}: {}", out.text);
    out.text
}

/// Ids of the nodes a memory_write created, in order.
fn created(report: &str) -> Vec<String> {
    report.lines().filter_map(|l| l.strip_prefix("- created [")).map(|l| l.split(']').next().unwrap().to_string()).collect()
}

#[tokio::test]
async fn items_are_filed_and_a_source_ingested_again_updates_what_it_fed() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.app.memory.queue_ingest(&ws, email("m1", "Arcadia conteste la facture 2024-118\nMerci de nous envoyer un avoir.")).unwrap();
    h.drain().await;
    let first = topics(&h, &ws);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].sources[0].reference, "m1");
    assert_eq!(first[0].created_by, MemoryAuthor::Ingest);

    h.app.memory.queue_ingest(&ws, email("m1", "Arcadia conteste la facture 2024-118 (corrigé)")).unwrap();
    h.drain().await;
    let again = topics(&h, &ws);
    assert_eq!(again.len(), 1, "the same source updates the node it fed");
    assert!(again[0].short.contains("corrigé"));
    let history = h.app.orch.read(|s| s.memory_history(&again[0].id));
    assert_eq!(history.iter().map(|c| c.op).collect::<Vec<_>>(), vec![ChangeOp::Create, ChangeOp::Edit]);
    assert_eq!(history[1].before.as_ref().unwrap().short, "Arcadia conteste la facture 2024-118");
    assert_eq!(statuses(&h), vec!["done", "done"]);
    h.close().await;
}

#[tokio::test]
async fn the_tree_tools_show_levels_paths_and_pages() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let mut changes = vec![
        json!({ "op": "create", "temp_id": "clients", "title": "Clients", "short": "Nos clients" }),
        json!({ "op": "create", "temp_id": "arcadia", "parent": "clients", "title": "Arcadia", "short": "Client industriel" }),
        json!({ "op": "create", "parent": "arcadia", "title": "Litige facture", "short": "Facture 2024-118 contestée" }),
    ];
    for i in 0..25 {
        changes.push(json!({ "op": "create", "parent": "clients", "title": format!("Prospect {i}"), "short": "Relance commerciale" }));
    }
    let report = call(&tools, "memory_write", json!({ "changes": changes })).await;
    let ids = created(&report);
    let (clients, arcadia) = (&ids[0], &ids[1]);

    let top = call(&tools, "memory_tree", json!({ "depth": 1 })).await;
    assert_eq!(top, format!("- [{clients}] Clients — Nos clients (+26 children)"));
    let deep = call(&tools, "memory_tree", json!({ "depth": 3 })).await;
    assert!(deep.contains("    - [") && deep.contains("Litige facture"), "{deep}");
    let around = call(&tools, "memory_tree", json!({ "ids": [arcadia] })).await;
    assert!(around.starts_with("path: Clients\n") && around.contains("  - [") && around.contains("Litige facture"), "{around}");

    let page1 = call(&tools, "memory_search", json!({ "keywords": ["relances", "commerciale"] })).await;
    assert_eq!(page1.lines().filter(|l| l.starts_with("- [")).count(), 20, "{page1}");
    assert!(page1.contains("in: Clients") && page1.ends_with("memory_search with page 2."), "{page1}");
    let page2 = call(&tools, "memory_search", json!({ "keywords": ["commerciale"], "page": 2 })).await;
    assert_eq!(page2.lines().filter(|l| l.starts_with("- [")).count(), 5, "{page2}");
    // The other language or a number finds it too, as long as one keyword matches.
    let invoice = call(&tools, "memory_search", json!({ "keywords": ["invoice", "2024-118"] })).await;
    assert!(invoice.contains("Litige facture") && invoice.contains("in: Clients › Arcadia"), "{invoice}");

    let detail = call(&tools, "memory_get", json!({ "ids": [arcadia] })).await;
    assert!(detail.contains("in: Clients") && detail.contains("children (1)") && detail.contains("short: Client industriel"), "{detail}");
    h.close().await;
}

#[tokio::test]
async fn writes_are_checked_applied_together_recorded_and_deletions_are_soft() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let arcadia = memory::note_entity(&h.app.orch, &ws, "Arcadia", EntityKind::Organization, &[], "", MemoryAuthor::User).unwrap();
    let report = call(
        &tools,
        "memory_write",
        json!({ "changes": [
            { "op": "create", "temp_id": "p", "title": "Projets", "short": "Projets en cours" },
            { "op": "create", "temp_id": "s", "parent": "p", "title": "Site web", "short": "Refonte du site", "links": [{ "to": arcadia, "label": "pour" }] },
        ] }),
    )
    .await;
    let ids = created(&report);
    let (projects, site) = (ids[0].clone(), ids[1].clone());
    assert!(h.app.orch.read(|s| s.memory_edge(&edge_id(&site, EdgeKind::Related, &arcadia))).is_some());

    // One refused change refuses the call; the error says which and why.
    let refused = tools
        .call(
            "memory_write",
            json!({ "changes": [
            { "op": "update", "id": projects, "title": "Projets 2027" },
            { "op": "update", "id": site, "short": "x".repeat(MAX_SHORT_CHARS + 1) },
        ] }),
        )
        .await;
    assert!(refused.is_error && refused.text.contains("change 2 (update)") && refused.text.contains("1024"), "{}", refused.text);
    assert_eq!(h.app.orch.read(|s| s.memory_node(&projects)).unwrap().title, "Projets");
    let cycle = tools.call("memory_write", json!({ "changes": [{ "op": "move", "id": projects, "parent": site }] })).await;
    assert!(cycle.is_error, "{}", cycle.text);
    let not_a_folder = tools.call("memory_write", json!({ "changes": [{ "op": "move", "id": site, "parent": arcadia }] })).await;
    assert!(not_a_folder.is_error, "a lexicon entry is no parent");

    // Deleted: hidden from the tree and the search, kept with its history, restorable.
    call(&tools, "memory_write", json!({ "changes": [{ "op": "delete", "id": projects, "reason": "terminé" }] })).await;
    assert_eq!(call(&tools, "memory_tree", json!({})).await, "The tree is empty.");
    assert_eq!(call(&tools, "memory_search", json!({ "keywords": ["refonte"] })).await, "Nothing matches.");
    assert!(h.app.orch.read(|s| retrieval::node_detail(s, &ws, &site, false)).is_none(), "views do not see it");
    assert!(call(&tools, "memory_get", json!({ "ids": [site] })).await.contains("DELETED"), "the agent does");
    call(&tools, "memory_write", json!({ "changes": [{ "op": "restore", "id": projects }] })).await;
    assert!(call(&tools, "memory_search", json!({ "keywords": ["refonte"] })).await.contains(&site));
    let history = h.app.orch.read(|s| s.memory_history(&site));
    let ops: Vec<ChangeOp> = history.iter().map(|c| c.op).collect();
    assert_eq!(ops, vec![ChangeOp::Create, ChangeOp::Link, ChangeOp::Delete, ChangeOp::Restore]);
    assert!(history[2].reason.contains("terminé") && history.iter().all(|c| c.by == MemoryAuthor::Ingest));
    assert_eq!(h.app.orch.read(|s| s.memory_node(&site)).unwrap().changes, 4);
    h.close().await;
}

/// Prompts of the agent's turns, with the conversation each resumed.
type Turns = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// A memory agent that records its turns and files each item as a node. Turns wait for
/// `gate`; with `lose` set, a resumed conversation is reported lost once.
struct ScriptedAgent {
    turns: Turns,
    gate: Arc<tokio::sync::Mutex<()>>,
    lose: Arc<AtomicBool>,
}

impl ProviderAdapter for ScriptedAgent {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Claude
    }
    fn models(&self, _: &Account) -> Vec<ModelOption> {
        vec![]
    }
    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(8);
        let number = {
            let mut turns = self.turns.lock().unwrap();
            turns.push((input.prompt.clone(), input.resume_session_id.clone()));
            turns.len()
        };
        let (gate, lose) = (self.gate.clone(), self.lose.clone());
        tokio::spawn(async move {
            let _open = gate.lock().await;
            if input.resume_session_id.is_some() && lose.swap(false, Ordering::SeqCst) {
                let _ = tx.send(ProviderEvent::Failed(Message::raw("No conversation found with session ID: x"))).await;
                return;
            }
            let session = input.resume_session_id.clone().unwrap_or_else(|| format!("s{number}"));
            let _ = tx.send(ProviderEvent::Session(session)).await;
            for part in input.prompt.split("\n## Item ").skip(1) {
                let id = part.lines().next().unwrap().trim();
                let change = json!({ "op": "create", "title": id, "short": "Noté", "items": [id] });
                let out = input.toolkit.call("memory_write", json!({ "changes": [change] })).await;
                assert!(!out.is_error, "{}", out.text);
            }
            let _ = tx.send(ProviderEvent::Text { key: "t".into(), text: "Filed.".into(), done: true }).await;
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}

#[tokio::test]
async fn the_agent_gets_whole_items_in_batches_and_keeps_its_conversation() {
    let turns = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(tokio::sync::Mutex::new(()));
    let lose = Arc::new(AtomicBool::new(false));
    let adapter: Arc<dyn ProviderAdapter> = Arc::new(ScriptedAgent { turns: turns.clone(), gate: gate.clone(), lose: lose.clone() });
    let adapters: Adapters = HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;

    // While the first turn runs, more arrives: it is given in the next turn.
    let held = gate.lock().await;
    h.app.memory.queue_ingest(&ws, note("Premier")).unwrap();
    wait_for(|| turns.lock().unwrap().len() == 1).await;
    let long = format!("Début. {} Fin du long texte.", "mot ".repeat(5000));
    let huge = format!("Énorme. {}", "x".repeat(agent::BATCH_CHARS + 50));
    let b = h.app.memory.queue_ingest(&ws, note("Deuxième")).unwrap();
    let c = h.app.memory.queue_ingest(&ws, note(&long)).unwrap();
    let d = h.app.memory.queue_ingest(&ws, note(&huge)).unwrap();
    drop(held);
    h.drain().await;

    let log = turns.lock().unwrap().clone();
    assert_eq!(log.len(), 3, "{:?}", log.iter().map(|t| t.0.len()).collect::<Vec<_>>());
    assert!(log[0].0.starts_with("# The memory tree now") && log[0].1.is_none());
    assert!(log[1].0.contains(&b) && log[1].0.contains(&c) && !log[1].0.contains(&d), "two items in one turn");
    assert!(log[1].0.contains(&long), "the whole content, uncut");
    assert_eq!(log[1].1.as_deref(), Some("s1"), "the conversation goes on");
    assert!(!log[1].0.contains("# The memory tree now"), "the stable part is not sent again");
    assert!(log[2].0.contains("memory_source_read") && log[2].0.len() < huge.len(), "an enormous item comes in part");
    assert_eq!(statuses(&h), vec!["done"; 4]);
    assert_eq!(topics(&h, &ws).len(), 4);
    assert_eq!(h.app.orch.read(|s| s.memory_session(&ws)).unwrap().turns, 3);

    // The rest of an enormous item can be read.
    let scope = MemoryScope { workspace_id: ws.clone(), items: HashMap::from([(d.clone(), agent::item_source(&d, &note("")))]) };
    let tools = ViewToolkit::for_memory(h.app.orch.clone(), scope);
    let rest = call(&tools, "memory_source_read", json!({ "ingest_id": d, "offset": agent::ITEM_PREVIEW_CHARS })).await;
    assert!(rest.starts_with('x') && rest.contains("continue with offset"), "{}", &rest[rest.len() - 80..]);

    // A long conversation is started again.
    h.app
        .orch
        .commit(|s| {
            let session = MemorySession { turns: agent::SESSION_MAX_TURNS, ..s.memory_session(&ws).unwrap() };
            Ok(Some(Commit { writes: vec![Write::SetMemorySession { workspace_id: ws.clone(), session: Some(session) }], ..Default::default() }))
        })
        .unwrap();
    h.app.memory.queue_ingest(&ws, note("Cinquième")).unwrap();
    h.drain().await;
    let log = turns.lock().unwrap().clone();
    assert!(log[3].1.is_none() && log[3].0.starts_with("# The memory tree now"));
    assert!(log[3].0.contains("Clients") || log[3].0.contains(&b), "the opening shows the tree as it is");

    // A conversation the provider lost is started again at once.
    lose.store(true, Ordering::SeqCst);
    h.app.memory.queue_ingest(&ws, note("Sixième")).unwrap();
    h.drain().await;
    let log = turns.lock().unwrap().clone();
    assert_eq!(log.len(), 6);
    assert_eq!(log[4].1.as_deref(), Some("s4"));
    assert!(log[5].1.is_none() && log[5].0.starts_with("# The memory tree now"));
    assert_eq!(statuses(&h), vec!["done"; 6]);
    h.close().await;
}

#[tokio::test]
async fn the_context_packet_points_to_ids() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    memory::note_fact(&h.app.orch, &ws, "Préfère les tableaux aux listes", MemoryAuthor::User).unwrap();
    let arcadia = memory::note_entity(&h.app.orch, &ws, "Arcadia", EntityKind::Organization, &[], "Client depuis 2019", MemoryAuthor::User).unwrap();
    let tools = agent_tools(&h, &ws);
    let report = call(
        &tools,
        "memory_write",
        json!({ "changes": [
            { "op": "create", "temp_id": "c", "title": "Clients", "short": "Nos clients" },
            { "op": "create", "parent": "c", "title": "Relance Arcadia", "short": "Facture impayée, relance prévue" },
        ] }),
    )
    .await;
    let ids = created(&report);
    let context = h.app.orch.read(|s| memory::prompt_context(s, &ws, "Prépare la relance pour Arcadia"));
    assert!(context.contains("Préfère les tableaux"), "{context}");
    assert!(context.contains(&format!("[{}] Clients", ids[0])), "top of the tree: {context}");
    assert!(context.contains(&format!("[{}] Relance Arcadia", ids[1])) && context.contains("(in: Clients)"), "{context}");
    assert!(context.contains(&format!("[{arcadia}]")), "{context}");
    assert!(context.len() < retrieval::PROFILE_CHARS + retrieval::PACKET_CHARS + 300, "{} chars", context.len());

    // Another workspace sees none of it.
    let (perso, _) = h.setup_workspace("Perso").await;
    let elsewhere = h.app.orch.read(|s| memory::prompt_context(s, &perso, "Prépare la relance pour Arcadia"));
    assert!(elsewhere.is_empty(), "{elsewhere}");
    h.close().await;
}

/// A builder turn that runs scripted tool calls; memory turns use the simulated agent.
struct Scripted {
    calls: Vec<(&'static str, Value)>,
    results: Arc<Mutex<Vec<String>>>,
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
        let (calls, results) = (self.calls.clone(), self.results.clone());
        tokio::spawn(async move {
            if input.toolkit.kind() == ToolkitKind::Memory {
                let text = beseem_server::providers::fake_memory_turn(&input.toolkit, &input.prompt).await;
                let _ = tx.send(ProviderEvent::Text { key: "t".into(), text, done: true }).await;
            } else {
                for (name, args) in calls {
                    let out = input.toolkit.call(name, args).await;
                    results.lock().unwrap().push(format!("{} {}", if out.is_error { "ERR" } else { "OK" }, out.text));
                }
            }
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}

/// Files each item of a batch as its own node, linked to the existing nodes whose title
/// its first line names (an ingestion agent that links what it relates to), unless held.
/// Other turns (a task) stay running until interrupted.
struct Linking {
    known: Arc<Mutex<Vec<(String, String)>>>,
    hold: Arc<AtomicBool>,
    hold_consolidation: Arc<AtomicBool>,
    batches: Arc<Mutex<Vec<usize>>>,
}

impl ProviderAdapter for Linking {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Claude
    }
    fn models(&self, _: &Account) -> Vec<ModelOption> {
        vec![]
    }
    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(8);
        let (known, hold, batches, hold_consolidation) = (self.known.clone(), self.hold.clone(), self.batches.clone(), self.hold_consolidation.clone());
        tokio::spawn(async move {
            match input.toolkit.kind() {
                ToolkitKind::Memory => {}
                // A consolidation that lasts while `hold_consolidation` is set.
                ToolkitKind::Consolidation => {
                    while hold_consolidation.load(Ordering::SeqCst) && !input.cancel.is_cancelled() {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    let _ = input.toolkit.call("consolidation_done", json!({ "summary": "Rien à revoir." })).await;
                    let _ = tx.send(ProviderEvent::Text { key: "t".into(), text: "Done.".into(), done: true }).await;
                    let _ = tx.send(ProviderEvent::Completed).await;
                    return;
                }
                ToolkitKind::Task => {
                    // Until interrupted.
                    input.cancel.cancelled().await;
                    return;
                }
                _ => {
                    let _ = tx.send(ProviderEvent::Completed).await;
                    return;
                }
            }
            while hold.load(Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            let parts: Vec<&str> = input.prompt.split("\n## Item ").skip(1).collect();
            batches.lock().unwrap().push(parts.len());
            for part in parts {
                let id = part.lines().next().unwrap_or_default().trim();
                let first = part.split("----- begin item ").nth(1).and_then(|r| r.lines().nth(1)).unwrap_or_default().trim().to_string();
                let links: Vec<Value> =
                    known.lock().unwrap().iter().filter(|(title, _)| first.contains(title.as_str())).map(|(_, to)| json!({ "to": to, "label": "même sujet" })).collect();
                let change = json!({ "op": "create", "title": first, "short": format!("Noté : {first}"), "links": links, "items": [id] });
                let out = input.toolkit.call("memory_write", json!({ "changes": [change] })).await;
                assert!(!out.is_error, "{}", out.text);
            }
            let _ = tx.send(ProviderEvent::Text { key: "t".into(), text: "Filed.".into(), done: true }).await;
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}

thread_local! {
    /// The linking agent's consolidation lasts while this is set (per test thread).
    static HOLD_CONSOLIDATION: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
}

/// A harness on the linking agent, a workspace with a view "v1" and a running task run "t1".
async fn linking_harness() -> (Harness, String, Arc<Mutex<Vec<(String, String)>>>, Arc<AtomicBool>, Arc<Mutex<Vec<usize>>>) {
    let (known, hold, batches) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::new())));
    let adapter: Arc<dyn ProviderAdapter> = Arc::new(Linking { known: known.clone(), hold: hold.clone(), hold_consolidation: HOLD_CONSOLIDATION.with(|h| h.clone()), batches: batches.clone() });
    let adapters: Adapters = HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Messages");
    wait_for(|| !matches!(h.run("r1").status, RunStatus::Queued | RunStatus::Running)).await;
    let task = json!({ "id": "nouveaux", "label": "Tâche", "instructions": "Analyse.", "input": {}, "outputKey": "inbox", "trigger": { "kind": "manual" }, "model": { "mode": "fast" } });
    assert!(h.dispatch(json!({ "type": "view.task.save", "viewId": "v1", "author": "user", "task": task })).ok);
    assert!(h.dispatch(json!({ "type": "view.task.run", "viewId": "v1", "taskId": "nouveaux", "runId": "t1" })).ok);
    h.wait_run("t1", RunStatus::Running).await;
    (h, ws, known, hold, batches)
}

fn task_tools(h: &Harness) -> ViewToolkit {
    ViewToolkit::new(h.app.orch.clone(), "t1".into(), ToolkitKind::Task)
}

async fn stop_task(h: Harness) {
    assert!(h.dispatch(json!({ "type": "run.interrupt", "runId": "t1" })).ok);
    h.wait_run("t1", RunStatus::Interrupted).await;
    h.close().await;
}

#[tokio::test]
async fn a_task_handing_content_to_the_memory_gets_what_was_filed_and_what_it_relates_to() {
    let (h, ws, known, _, _) = linking_harness().await;
    let report = call(
        &agent_tools(&h, &ws),
        "memory_write",
        json!({ "changes": [
            { "op": "create", "temp_id": "c", "title": "Banque", "short": "Comptes et cartes" },
            { "op": "create", "parent": "c", "title": "Paiements refusés", "short": "Solde insuffisant sur Revolut" },
            { "op": "create", "title": "Recrutement", "short": "Entretiens du trimestre" },
        ] }),
    )
    .await;
    let ids = created(&report);
    known.lock().unwrap().extend([("Paiements refusés".to_string(), ids[1].clone()), ("Recrutement".to_string(), ids[2].clone())]);

    let out = task_tools(&h)
        .call("memory_ingest", json!({ "content": "Revolut : Paiements refusés, solde insuffisant\nVotre paiement de 42 EUR a été refusé.", "source": { "kind": "email", "ref": "m1" } }))
        .await;
    assert!(!out.is_error, "{}", out.text);
    let text = out.text;
    let filed = topics(&h, &ws).into_iter().find(|n| n.sources.iter().any(|s| s.reference == "m1")).expect("filed before the call returned");
    let (wrote, related) = text.split_once("Related subjects").unwrap();
    assert!(wrote.contains(&format!("[{}] Revolut : Paiements refusés", filed.id)) && wrote.contains("(in: top level)"), "{text}");
    assert!(related.contains(&format!("[{}] Paiements refusés — Solde insuffisant sur Revolut (in: Banque)", ids[1])), "{text}");
    assert!(!text.contains(&ids[2]), "not related: {text}");
    stop_task(h).await;
}

#[tokio::test]
async fn concurrent_ingests_each_get_their_own_item() {
    let (h, ws, known, hold, batches) = linking_harness().await;
    let report = call(
        &agent_tools(&h, &ws),
        "memory_write",
        json!({ "changes": [{ "op": "create", "title": "Contrat Altéa", "short": "Signature en cours" }, { "op": "create", "title": "Budget 2027", "short": "Arbitrages" }] }),
    )
    .await;
    let ids = created(&report);
    known.lock().unwrap().extend([("Contrat Altéa".to_string(), ids[0].clone()), ("Budget 2027".to_string(), ids[1].clone())]);
    // Held while all are queued: the agent then files them in one batch.
    hold.store(true, Ordering::SeqCst);
    let (a, b, c) = (task_tools(&h), task_tools(&h), task_tools(&h));
    let release = async {
        wait_for(|| statuses(&h).len() == 3).await;
        hold.store(false, Ordering::SeqCst);
    };
    let (ra, rb, rc, _) = tokio::join!(
        a.call("memory_ingest", json!({ "content": "Contrat Altéa signé par Claire", "source": { "kind": "email", "ref": "a" } })),
        b.call("memory_ingest", json!({ "content": "Budget 2027 : comité demain", "source": { "kind": "email", "ref": "b" } })),
        c.call("memory_ingest", json!({ "content": "Lettre du matin", "source": { "kind": "email", "ref": "c" } })),
        release,
    );
    assert!(ra.text.contains("Contrat Altéa signé") && ra.text.contains(&format!("[{}] Contrat Altéa", ids[0])) && !ra.text.contains(&ids[1]), "{}", ra.text);
    assert!(rb.text.contains("Budget 2027 : comité") && rb.text.contains(&format!("[{}] Budget 2027", ids[1])) && !rb.text.contains(&ids[0]), "{}", rb.text);
    assert!(rc.text.contains("Lettre du matin") && rc.text.ends_with("already in the memory:\n- none"), "{}", rc.text);
    assert!(!ra.text.contains("Budget") && !rb.text.contains("Altéa"), "each its own");
    assert_eq!(batches.lock().unwrap().iter().sum::<usize>(), 3, "{batches:?}");
    stop_task(h).await;
}

#[tokio::test]
async fn an_ingest_not_filed_in_time_lets_the_task_go_on() {
    let (h, ws, _, hold, _) = linking_harness().await;
    hold.store(true, Ordering::SeqCst);
    let out = task_tools(&h).with_ingest_wait(std::time::Duration::from_millis(400)).call("memory_ingest", json!({ "content": "Relance fournisseur" })).await;
    assert!(!out.is_error && out.text.contains("Still being filed in the background: related subjects unknown"), "{}", out.text);
    // It is still filed afterwards.
    hold.store(false, Ordering::SeqCst);
    wait_for(|| statuses(&h) == ["done"]).await;
    assert_eq!(topics(&h, &ws).len(), 1);
    // A view's conversation does not wait.
    let builder = ViewToolkit::new(h.app.orch.clone(), "t1".into(), ToolkitKind::Builder);
    hold.store(true, Ordering::SeqCst);
    let queued = builder.call("memory_ingest", json!({ "content": "Autre chose" })).await;
    assert!(queued.text.starts_with("Queued for the memory"), "{}", queued.text);
    hold.store(false, Ordering::SeqCst);
    stop_task(h).await;
}

#[tokio::test]
async fn the_ai_of_a_view_notes_reads_and_hands_content_to_the_memory() {
    let results = Arc::new(Mutex::new(Vec::new()));
    let adapter: Arc<dyn ProviderAdapter> = Arc::new(Scripted {
        calls: vec![
            ("memory_note", json!({ "text": "Clôture mensuelle le 5" })),
            ("memory_entity", json!({ "name": "DAF", "kind": "term", "note": "Directeur administratif et financier" })),
            ("memory_ingest", json!({ "content": "Décision : le budget 2027 est gelé jusqu'en mars.", "occurred_at": "2026-11-25" })),
            ("memory_search", json!({ "keywords": ["DAF"] })),
            ("memory_tree", json!({})),
            ("memory_write", json!({ "changes": [{ "op": "create", "title": "x", "short": "x" }] })),
        ],
        results: results.clone(),
    });
    let adapters: Adapters = HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Budget");
    h.drain().await;
    let results = results.lock().unwrap().clone();
    assert!(results[..5].iter().all(|r| r.starts_with("OK")), "{results:?}");
    assert!(results[3].contains("Directeur administratif"), "{}", results[3]);
    assert!(results[5].starts_with("ERR"), "views never write the tree: {}", results[5]);
    let facts = h.app.orch.read(|s| s.memory_nodes(&ws, NodeKind::Fact, 10));
    assert_eq!((facts.len(), facts[0].created_by), (1, MemoryAuthor::Ai));
    let filed = topics(&h, &ws);
    assert_eq!(filed.len(), 1, "the ingestion ran in the background");
    assert!(filed[0].body.contains("budget 2027 est gelé"));
    h.close().await;
}

#[test]
fn views_and_tasks_read_the_tree_and_only_the_agent_writes_it() {
    let names = |kind| beseem_server::tools::definitions(kind).iter().map(|t| t.name).collect::<Vec<_>>();
    let (builder, task, agent) = (names(ToolkitKind::Builder), names(ToolkitKind::Task), names(ToolkitKind::Memory));
    for read in ["memory_tree", "memory_search", "memory_get"] {
        assert!(builder.contains(&read) && task.contains(&read) && agent.contains(&read), "{read}");
    }
    assert!(builder.contains(&"memory_ingest") && task.contains(&"memory_ingest"));
    assert!(!builder.contains(&"memory_write") && !task.contains(&"memory_write"));
    assert!(!task.contains(&"memory_note") && !task.contains(&"memory_entity"));
    assert!(agent.contains(&"memory_write") && agent.contains(&"memory_entity") && agent.contains(&"memory_source_read"));
    assert!(!agent.contains(&"memory_ingest") && !agent.contains(&"view_write") && !agent.contains(&"memory_note"));
    assert!(beseem_server::tools::all_tool_names().contains(&"memory_write"), "allowed for the CLI");
}

#[tokio::test]
async fn clearing_the_memory_keeps_the_profile_and_lexicon_unless_asked() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    memory::note_fact(&h.app.orch, &ws, "Clôture le 5", MemoryAuthor::User).unwrap();
    let arcadia = memory::note_entity(&h.app.orch, &ws, "Arcadia", EntityKind::Organization, &[], "", MemoryAuthor::User).unwrap();
    let tools = agent_tools(&h, &ws);
    let report =
        call(&tools, "memory_write", json!({ "changes": [{ "op": "create", "title": "Arcadia", "short": "Client", "links": [{ "to": arcadia }] }] }))
            .await;
    let node = created(&report)[0].clone();
    // Something queued, and a conversation: both go with the tree.
    h.app
        .orch
        .commit(|_| {
            let session =
                MemorySession { account_id: "a".into(), model: String::new(), session_id: "s".into(), turns: 1, chars: 1, started_at: String::new() };
            Ok(Some(Commit {
                writes: vec![
                    Write::QueueIngest { id: "ing_waiting".into(), workspace_id: ws.clone(), request: note("plus tard"), at: "2026-12-01".into() },
                    Write::SetMemorySession { workspace_id: ws.clone(), session: Some(session) },
                ],
                ..Default::default()
            }))
        })
        .unwrap();

    assert!(h.dispatch(json!({ "type": "memory.clear", "workspaceId": ws })).ok);
    assert!(topics(&h, &ws).is_empty() && h.app.orch.read(|s| s.memory_history(&node)).is_empty());
    assert!(h.app.orch.read(|s| s.memory_edges(&arcadia)).is_empty(), "links to the tree went with it");
    assert!(h.app.orch.read(|s| s.queued_ingests(&ws, 10)).is_empty() && h.app.orch.read(|s| s.memory_session(&ws)).is_none());
    assert_eq!(h.app.orch.read(|s| s.memory_nodes(&ws, NodeKind::Fact, 10)).len(), 1);
    assert_eq!(h.app.orch.read(|s| s.memory_nodes(&ws, NodeKind::Entity, 10)).len(), 1);
    assert_eq!(call(&tools, "memory_search", json!({ "keywords": ["client"] })).await, "Nothing matches.");

    assert!(h.dispatch(json!({ "type": "memory.clear", "workspaceId": ws, "profile": true, "lexicon": true })).ok);
    assert!(h.app.orch.read(|s| s.memory_nodes(&ws, NodeKind::Fact, 10)).is_empty());
    assert!(h.app.orch.read(|s| s.memory_nodes(&ws, NodeKind::Entity, 10)).is_empty());
    assert!(h.app.orch.read(|s| retrieval::match_entities(s, &ws, "Arcadia")).is_empty());
    h.close().await;
}

#[tokio::test]
async fn the_user_edits_and_deletes_nodes_of_the_tree() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let tools = agent_tools(&h, &ws);
    let node = created(&call(&tools, "memory_write", json!({ "changes": [{ "op": "create", "title": "Banque", "short": "Compte courant" }] })).await)
        [0]
    .clone();
    let edit = |short: &str| {
        h.dispatch(
            json!({ "type": "memory.node.edit", "workspaceId": ws, "nodeId": node, "title": "Banque", "short": short, "body": "IBAN au dossier" }),
        )
    };
    assert!(edit("Compte courant et épargne").ok);
    assert!(!edit(&"x".repeat(MAX_SHORT_CHARS + 1)).ok);
    let history = h.app.orch.read(|s| s.memory_history(&node));
    assert_eq!((history.len(), history[1].by), (2, MemoryAuthor::User));
    assert!(h.dispatch(json!({ "type": "memory.node.remove", "workspaceId": ws, "nodeId": node })).ok);
    let removed = h.app.orch.read(|s| s.memory_node(&node)).unwrap();
    assert!(removed.deleted_at.is_some(), "kept for the consolidation");
    assert!(h.app.orch.read(|s| memory::snapshot(s, &ws))["nodes"].as_array().unwrap().is_empty());
    h.close().await;
}

#[tokio::test]
async fn tasks_filling_every_slot_do_not_keep_the_memory_from_filing() {
    let (h, ws, _, _, _) = linking_harness().await;
    // Three more views, each with a task that runs until interrupted: the four slots are taken.
    for n in 2..=4 {
        let (view, run) = (format!("v{n}"), format!("t{n}"));
        h.create_view(&ws, &view, &format!("r{n}"), "Messages");
        wait_for(|| !matches!(h.run(&format!("r{n}")).status, RunStatus::Queued | RunStatus::Running)).await;
        let task = json!({ "id": "long", "label": "Tâche", "instructions": "Attends.", "input": {}, "outputKey": "x", "trigger": { "kind": "manual" }, "model": { "mode": "fast" } });
        assert!(h.dispatch(json!({ "type": "view.task.save", "viewId": view, "author": "user", "task": task })).ok);
        assert!(h.dispatch(json!({ "type": "view.task.run", "viewId": view, "taskId": "long", "runId": run })).ok);
        h.wait_run(&run, RunStatus::Running).await;
    }
    let out = task_tools(&h).with_ingest_wait(std::time::Duration::from_secs(5)).call("memory_ingest", json!({ "content": "Relance fournisseur" })).await;
    assert!(out.text.contains("Filed. Nodes it wrote or updated:\n- ["), "{}", out.text);
    for n in 2..=4 {
        assert!(h.dispatch(json!({ "type": "run.interrupt", "runId": format!("t{n}") })).ok);
    }
    stop_task(h).await;
}

#[tokio::test]
async fn filing_goes_on_while_a_consolidation_runs() {
    let hold = HOLD_CONSOLIDATION.with(|h| h.clone());
    hold.store(true, Ordering::SeqCst);
    let (h, ws, _, _, _) = linking_harness().await;
    call(&agent_tools(&h, &ws), "memory_write", json!({ "changes": [{ "op": "create", "title": "Banque", "short": "Compte courant" }] })).await;
    let consolidation = h.app.memory.consolidate(&ws, false).unwrap();
    wait_for(|| h.app.orch.read(|s| s.memory_consolidation(&consolidation.id)).is_some_and(|c| c.status == ConsolidationStatus::Running)).await;
    let out = task_tools(&h).with_ingest_wait(std::time::Duration::from_secs(5)).call("memory_ingest", json!({ "content": "Relance fournisseur" })).await;
    assert!(out.text.contains("Filed. Nodes it wrote or updated:\n- ["), "{}", out.text);
    assert!(h.app.orch.read(|s| s.memory_consolidation(&consolidation.id)).unwrap().status.is_active(), "still consolidating");
    hold.store(false, Ordering::SeqCst);
    wait_for(|| h.app.orch.read(|s| s.memory_consolidation(&consolidation.id)).is_some_and(|c| !c.status.is_active())).await;
    stop_task(h).await;
}
