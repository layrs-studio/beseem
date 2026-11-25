mod common;

use beseem_core::rpc::ModelOption;
use beseem_core::*;
use beseem_server::providers::{Adapters, ProviderAdapter, ProviderEvent, TurnInput};
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// A provider whose turn runs a scripted list of tool calls.
struct Scripted {
    calls: Vec<(&'static str, Value)>,
    results: Arc<Mutex<Vec<String>>>,
    captured: Arc<Mutex<Option<Arc<beseem_server::tools::ViewToolkit>>>>,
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
        let (calls, results, captured) = (self.calls.clone(), self.results.clone(), self.captured.clone());
        tokio::spawn(async move {
            *captured.lock().unwrap() = Some(input.toolkit.clone());
            for (name, args) in calls {
                let out = input.toolkit.call(name, args).await;
                results.lock().unwrap().push(format!("{} {}", if out.is_error { "ERR" } else { "OK" }, out.text));
            }
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}

type Captured = Arc<Mutex<Option<Arc<beseem_server::tools::ViewToolkit>>>>;

fn scripted(calls: Vec<(&'static str, Value)>) -> (Adapters, Arc<Mutex<Vec<String>>>, Captured) {
    let results = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::new(Mutex::new(None));
    let adapter: Arc<dyn ProviderAdapter> = Arc::new(Scripted { calls, results: results.clone(), captured: captured.clone() });
    (HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]), results, captured)
}

#[tokio::test]
async fn the_canvas_is_edited_with_exact_replacements_and_each_change_is_a_version() {
    let (adapters, results, _) = scripted(vec![
        ("view_write", json!({ "html": "<h1>Congés</h1><p>A</p><p>A</p>", "summary": "v1" })),
        ("view_edit", json!({ "edits": [{ "old_string": "Congés", "new_string": "Absences" }], "summary": "renomme" })),
        ("view_edit", json!({ "edits": [{ "old_string": "<p>A</p>", "new_string": "x" }], "summary": "ambigu" })),
        ("view_edit", json!({ "edits": [{ "old_string": "absent", "new_string": "x" }], "summary": "absent" })),
        ("view_set_title", json!({ "title": "Absences de l'équipe" })),
        ("view_set_layout", json!({ "prompt_dock": "right" })),
        ("store_set", json!({ "key": "équipe", "value": ["Karim", "Inès"] })),
        ("view_read", json!({})),
    ]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Congés");
    h.drain().await;
    let results = results.lock().unwrap().clone();
    assert_eq!(results[0], "OK Saved as version 1.");
    assert_eq!(results[1], "OK Saved as version 2.");
    assert!(results[2].starts_with("ERR") && results[2].contains("more than once"), "{}", results[2]);
    assert!(results[3].starts_with("ERR") && results[3].contains("not found"), "{}", results[3]);
    let read: Value = serde_json::from_str(results[7].trim_start_matches("OK ")).unwrap();
    assert_eq!(read["title"], "Absences de l'équipe");
    assert_eq!(read["currentVersion"], 2);
    assert_eq!(read["promptDock"], "right");
    assert_eq!(read["storeKeys"], json!(["équipe"]));
    assert_eq!(read["html"], "<h1>Absences</h1><p>A</p><p>A</p>");
    let view = h.view("v1");
    assert_eq!((view.latest_version, view.layout.prompt_dock), (2, PromptDock::Right));
    h.close().await;
}

#[tokio::test]
async fn tools_refuse_to_write_once_the_run_is_over() {
    let (adapters, _, captured) = scripted(vec![]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Test");
    h.drain().await;
    let toolkit = captured.lock().unwrap().clone().unwrap();
    let late = toolkit.call("view_write", json!({ "html": "<p>trop tard</p>", "summary": "late" })).await;
    assert!(late.is_error);
    assert_eq!(h.view("v1").latest_version, 0);
    h.close().await;
}
