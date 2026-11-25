mod common;

use beseem_core::decide::ReadModel;
use beseem_core::rpc::ModelOption;
use beseem_core::*;
use beseem_server::memory::{self, retrieval};
use beseem_server::providers::{Adapters, ProviderAdapter, ProviderEvent, TurnInput};
use beseem_server::tools::ToolkitKind;
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn email(reference: &str, thread: &str, content: &str) -> IngestRequest {
    IngestRequest {
        content: content.into(),
        source: Some(SourceRef { kind: "email".into(), reference: reference.into(), url: None, thread_key: Some(thread.into()) }),
        occurred_at: Some("2026-11-24".into()),
        topic_id: None,
        entities: vec![],
    }
}

fn nodes(h: &Harness, ws: &str, kind: NodeKind) -> Vec<MemoryNode> {
    h.app.orch.read(|s| s.memory_nodes(ws, kind, 100))
}

fn edge(h: &Harness, from: &str, kind: EdgeKind, to: &str) -> Option<MemoryEdge> {
    h.app.orch.read(|s| s.memory_edge(&edge_id(from, kind, to)))
}

async fn ingest(h: &Harness, ws: &str, request: IngestRequest) -> String {
    let id = h.app.memory.queue_ingest(ws, request).unwrap();
    h.drain().await;
    let entry: Option<String> =
        h.app.orch.db().lock().query_row("SELECT entry_id FROM memory_ingests WHERE id = ?1", [&id], |r| r.get(0)).unwrap();
    entry.expect("ingestion settled with an entry")
}

#[tokio::test]
async fn ingested_items_are_filed_and_a_thread_stays_together() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let first = ingest(&h, &ws, email("m1", "t1", "Arcadia conteste la facture 2024-118\nMerci de nous envoyer un avoir.")).await;
    let topics = nodes(&h, &ws, NodeKind::Topic);
    assert_eq!(topics.len(), 1, "a new topic for a new subject");
    let topic = &topics[0];
    assert_eq!(edge(&h, &first, EdgeKind::About, &topic.id).unwrap().status, EdgeStatus::Active);
    // The topic's summary was rewritten in the background, then marked done.
    assert!(topic.body.starts_with("Latest:") && !topic.summary_pending, "{topic:?}");

    let second = ingest(&h, &ws, email("m2", "t1", "Relance : toujours pas d'avoir pour la facture.")).await;
    assert_eq!(nodes(&h, &ws, NodeKind::Topic).len(), 1, "same thread, same topic, without asking the model");
    assert!(edge(&h, &second, EdgeKind::About, &topic.id).is_some());
    assert_eq!(edge(&h, &second, EdgeKind::Follows, &first).unwrap().status, EdgeStatus::Active);

    // The same source again updates its entry instead of adding one.
    let again = ingest(&h, &ws, email("m1", "t1", "Arcadia conteste la facture 2024-118 (corrigé)")).await;
    assert_eq!(again, first);
    assert_eq!(nodes(&h, &ws, NodeKind::Entry).len(), 2);
    h.close().await;
}

#[tokio::test]
async fn known_names_and_addresses_are_linked_without_ai() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let jpm = memory::note_entity(&h.app.orch, &ws, "Jean-Pierre Martin", EntityKind::Person, &["JPM".into(), "jp.martin@arcadia.fr".into()], "DAF d'Arcadia").unwrap();
    let entry = ingest(&h, &ws, email("m1", "t1", "De la part de jp.martin@arcadia.fr : le budget est validé.")).await;
    assert_eq!(edge(&h, &entry, EdgeKind::Involves, &jpm).unwrap().status, EdgeStatus::Active);
    let other = ingest(&h, &ws, email("m2", "t2", "Point avec jpm. demain sur la clôture.")).await;
    assert!(edge(&h, &other, EdgeKind::Involves, &jpm).is_some(), "acronym, any case, followed by a dot");
    // A name inside another word is not a match.
    let none = ingest(&h, &ws, email("m3", "t3", "Les JPMorgan reports arrivent.")).await;
    assert!(edge(&h, &none, EdgeKind::Involves, &jpm).is_none());
    h.close().await;
}

#[tokio::test]
async fn a_filing_the_user_refused_is_never_proposed_again() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let entry = ingest(&h, &ws, email("m1", "t1", "Commande de fournitures pour le bureau de Lyon")).await;
    let topic = nodes(&h, &ws, NodeKind::Topic)[0].id.clone();
    assert!(h.dispatch(json!({ "type": "memory.entry.move", "workspaceId": ws, "entryId": entry, "topicId": null })).ok);
    assert_eq!(edge(&h, &entry, EdgeKind::About, &topic).unwrap().status, EdgeStatus::Rejected);
    ingest(&h, &ws, email("m1", "t1", "Commande de fournitures pour le bureau de Lyon (bis)")).await;
    assert_eq!(edge(&h, &entry, EdgeKind::About, &topic).unwrap().status, EdgeStatus::Rejected);
    h.close().await;
}

/// A provider whose memory answers are scripted; other turns complete at once.
struct ScriptedMemory(Arc<Mutex<Vec<String>>>);

impl ProviderAdapter for ScriptedMemory {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Claude
    }
    fn models(&self, _: &Account) -> Vec<ModelOption> {
        vec![]
    }
    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(8);
        let answer = if input.toolkit.kind() == ToolkitKind::Memory && !input.instructions.contains("summarize a topic") {
            self.0.lock().unwrap().pop()
        } else {
            Some("Résumé.".to_string())
        };
        tokio::spawn(async move {
            if let Some(text) = answer {
                let _ = tx.send(ProviderEvent::Text { key: "t".into(), text, done: true }).await;
            }
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}

#[tokio::test]
async fn the_model_only_links_what_it_was_given_and_duplicates_wait_for_the_user() {
    let answers = Arc::new(Mutex::new(Vec::new()));
    let adapter: Arc<dyn ProviderAdapter> = Arc::new(ScriptedMemory(answers.clone()));
    let adapters: Adapters = HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let jpm = memory::note_entity(&h.app.orch, &ws, "JPM", EntityKind::Person, &[], "").unwrap();
    answers.lock().unwrap().push(
        json!({
            "topic": { "new": { "title": "Litige Arcadia" } },
            "entry": { "summary": "Jean-Pierre Martin conteste la facture", "facts": ["avoir : 1 240 €"], "dates": [{ "what": "réponse", "when": "2026-11-28" }] },
            "entities": [{ "name": "Jean-Pierre Martin", "kind": "person", "note": "DAF" }, { "name": "Facture 2024-118", "kind": "document" }],
            "links": [
                { "from": "Jean-Pierre Martin", "to": jpm, "type": "same_as", "confidence": 0.95 },
                { "from": "new", "to": "Facture 2024-118", "type": "refers_to", "confidence": 0.9 },
                { "from": "new", "to": "mem_invented", "type": "depends_on", "confidence": 0.99 },
                { "from": "new", "to": jpm, "type": "supersedes", "confidence": 0.3 }
            ]
        })
        .to_string(),
    );
    let entry = ingest(&h, &ws, email("m1", "t1", "JPM : nous contestons la facture 2024-118.")).await;
    let entities = nodes(&h, &ws, NodeKind::Entity);
    let named = |name: &str| entities.iter().find(|e| e.title == name).unwrap().id.clone();
    let (martin, invoice) = (named("Jean-Pierre Martin"), named("Facture 2024-118"));
    assert_eq!(edge(&h, &martin, EdgeKind::SameAs, &jpm).unwrap().status, EdgeStatus::Suggested, "a duplicate is a question for the user");
    assert_eq!(edge(&h, &entry, EdgeKind::RefersTo, &invoice).unwrap().status, EdgeStatus::Active);
    assert!(edge(&h, &entry, EdgeKind::DependsOn, "mem_invented").is_none(), "ids it was not given are dropped");
    assert!(edge(&h, &entry, EdgeKind::Supersedes, &jpm).is_none(), "low confidence is dropped");
    let node = h.app.orch.read(|s| s.memory_node(&entry)).unwrap();
    assert_eq!((node.body.as_str(), node.dates.len()), ("avoir : 1 240 €", 1));
    h.close().await;
}

#[tokio::test]
async fn the_context_packet_is_small_and_points_to_ids() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    memory::note_fact(&h.app.orch, &ws, "Préfère les tableaux aux listes", MemoryAuthor::User).unwrap();
    let arcadia = memory::note_entity(&h.app.orch, &ws, "Arcadia", EntityKind::Organization, &[], "Client depuis 2019").unwrap();
    for i in 0..12 {
        ingest(&h, &ws, email(&format!("m{i}"), "t1", &format!("Arcadia : relance numéro {i} sur la facture {}", "x".repeat(400)))).await;
    }
    let context = h.app.orch.read(|s| memory::prompt_context(s, &ws, "Prépare une réponse à Arcadia"));
    assert!(context.contains("Préfère les tableaux"), "{context}");
    assert!(context.contains(&format!("[{arcadia}]")));
    let topic = nodes(&h, &ws, NodeKind::Topic)[0].id.clone();
    assert!(context.contains(&format!("[{topic}]")), "{context}");
    assert!(context.len() < retrieval::PROFILE_CHARS + retrieval::PACKET_CHARS + 300, "{} chars", context.len());

    // Another workspace sees none of it.
    let (perso, _) = h.setup_workspace("Perso").await;
    let elsewhere = h.app.orch.read(|s| memory::prompt_context(s, &perso, "Prépare une réponse à Arcadia"));
    assert!(elsewhere.is_empty(), "{elsewhere}");
    h.close().await;
}

/// A builder turn that runs scripted tool calls (see tests/tools.rs).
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
                let text = beseem_server::providers::fake_memory_answer(&input.instructions, &input.prompt);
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
            ("memory_search", json!({ "query": "DAF" })),
        ],
        results: results.clone(),
    });
    let adapters: Adapters = HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Budget");
    h.drain().await;
    let results = results.lock().unwrap().clone();
    assert!(results.iter().all(|r| r.starts_with("OK")), "{results:?}");
    assert!(results[3].contains("Directeur administratif"), "{}", results[3]);
    let facts = nodes(&h, &ws, NodeKind::Fact);
    assert_eq!((facts.len(), facts[0].created_by), (1, MemoryAuthor::Ai));
    assert_eq!(nodes(&h, &ws, NodeKind::Entry).len(), 1, "the ingestion ran in the background");
    h.close().await;
}

#[test]
fn tasks_read_the_memory_but_never_write_the_profile() {
    let names: Vec<&str> = beseem_server::tools::definitions(ToolkitKind::Task).iter().map(|t| t.name).collect();
    assert!(names.contains(&"memory_search") && names.contains(&"memory_ingest"));
    assert!(!names.contains(&"memory_note") && !names.contains(&"memory_entity"));
    assert!(beseem_server::tools::definitions(ToolkitKind::Memory).is_empty());
}
