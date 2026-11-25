mod common;

use beseem_core::*;
use beseem_server::catalog;
use common::*;
use serde_json::{json, Value};

fn import(h: &Harness, ws: &str, view_id: &str, export: &ViewExport, with_data: bool) -> CommandResult {
    h.dispatch(json!({
        "type": "view.import", "viewId": view_id, "workspaceId": ws,
        "export": serde_json::to_value(export).unwrap(), "withData": with_data,
    }))
}

#[tokio::test]
async fn every_preset_parses_and_imports() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let presets = catalog::presets();
    assert_eq!(presets.len(), 6, "a preset file does not parse");
    for (i, preset) in presets.iter().enumerate() {
        let meta = preset.export.meta.as_ref().expect("presets carry a description");
        assert!(!meta.description.is_empty(), "{}", preset.id);
        assert!(preset.export.store.as_ref().is_some_and(|s| !s.is_empty()), "{} has no example data", preset.id);
        let id = format!("p{i}");
        let result = import(&h, &ws, &id, &preset.export, true);
        assert!(result.ok, "{}: {result:?}", preset.id);
        let view = h.view(&id);
        assert_eq!((view.status, view.current_version), (ViewStatus::Idle, 1));
        assert_eq!(h.version_html(&id, 1), preset.export.view.html);
    }
    h.close().await;
}

#[tokio::test]
async fn an_exported_view_comes_back_identical() {
    let h = harness().await;
    let (ws, account) = h.setup_workspace("Travail").await;
    assert!(h.create_view(&ws, "v1", "r1", "Mails").ok);
    h.drain().await;
    let save = h.dispatch(json!({
        "type": "view.task.save", "viewId": "v1", "author": "user",
        "task": { "id": "sum", "label": "Résumé", "instructions": "Résume.", "input": {},
                  "outputKey": "sum", "trigger": { "kind": "manual" },
                  "model": { "mode": "custom", "selection": { "accountId": account, "model": "sonnet" } } }
    }));
    assert!(save.ok, "{save:?}");

    let with_data = h.app.orch.read(|s| catalog::export_view(s, "v1", true)).unwrap();
    let template = h.app.orch.read(|s| catalog::export_view(s, "v1", false)).unwrap();
    assert!(template.store.is_none());
    assert_eq!(with_data.view.tasks.len(), 1);

    // Through JSON, as a file would.
    let file: Value = serde_json::to_value(&with_data).unwrap();
    assert_eq!(file["format"], "beseem.view");
    let back: ViewExport = serde_json::from_value(file).unwrap();
    assert!(import(&h, &ws, "v2", &back, true).ok);
    let copy = h.view("v2");
    assert_eq!(copy.title, h.view("v1").title);
    assert_eq!(h.version_html("v2", 1), h.version_html("v1", h.view("v1").current_version));
    // A model chosen on another machine means nothing here.
    assert_eq!(copy.tasks[0].definition.model, TaskModel::Fast);
    let original = h.app.orch.read(|s| s.store_entries("v1")).len();
    assert_eq!(h.app.orch.read(|s| s.store_entries("v2")).len(), original);

    // Without the data, the store stays empty.
    assert!(import(&h, &ws, "v3", &back, false).ok);
    assert!(h.app.orch.read(|s| s.store_entries("v3")).is_empty());
    h.close().await;
}

#[tokio::test]
async fn files_that_are_not_views_are_refused() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let mut export = catalog::presets().remove(0).export;

    export.format = "something.else".into();
    let result = import(&h, &ws, "a", &export, false);
    assert_eq!(result.code.as_deref(), Some("unsupported_export"));

    export.format = VIEW_EXPORT_FORMAT.into();
    export.version = VIEW_EXPORT_VERSION + 1;
    assert_eq!(import(&h, &ws, "b", &export, false).code.as_deref(), Some("unsupported_export"));

    export.version = VIEW_EXPORT_VERSION;
    export.view.html = "   ".into();
    assert_eq!(import(&h, &ws, "c", &export, false).code.as_deref(), Some("invalid_export"));
    assert!(h.app.orch.read(|s| s.view("a").or(s.view("b")).or(s.view("c"))).is_none());
    h.close().await;
}
