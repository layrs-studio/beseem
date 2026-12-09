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
