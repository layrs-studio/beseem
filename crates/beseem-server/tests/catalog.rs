mod common;

use beseem_core::decide::Write;
use beseem_core::services::{self, ConnectedService, ServiceProvider};
use beseem_core::*;
use beseem_server::catalog;
use beseem_server::orchestrator::Commit;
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
    assert_eq!(presets.len(), 7, "a preset file does not parse");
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
        assert_eq!(h.app.orch.read(|s| s.versions(&id))[0].label(), "1.0", "an imported view starts at 1.0");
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

/// A connected mailbox (reports `mail.new`), published as the connection pages do.
fn mailbox(h: &Harness, ws: &str, id: &str) -> Connector {
    let connector = mail_connector(ws, id);
    publish(h, connector.clone());
    connector
}

fn mail_connector(ws: &str, id: &str) -> Connector {
    let service = ConnectedService {
        provider: ServiceProvider::Mail,
        account: "anne@exemple.fr".into(),
        products: vec![services::MAIL_PRODUCT.into()],
        needs_reconnect: false,
        microsoft: false,
        connected_at: Some("2026-12-09T08:00:00.000Z".into()),
    };
    Connector {
        id: id.into(),
        workspace_id: ws.into(),
        name: service.default_name(false),
        login_id: None,
        version: 1,
        manifest: services::mail_manifest(),
        approved_hosts: vec![],
        approved_writes: vec![],
        paused: false,
        last_run_at: None,
        last_error: None,
        origin_view_id: None,
        repair_run_id: None,
        auto_repair_spent: false,
        service: Some(service),
        confirm_each: vec![],
        created_at: "2026-12-09T08:00:00.000Z".into(),
        updated_at: "2026-12-09T08:00:00.000Z".into(),
    }
}

fn publish(h: &Harness, connector: Connector) {
    h.app.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::ConnectorUpserted { connector }])))).unwrap();
}

fn inbox_preset() -> ViewExport {
    catalog::presets().into_iter().find(|p| p.id == "priority-inbox").unwrap().export
}

fn keys(h: &Harness, view_id: &str) -> Vec<String> {
    h.app.orch.read(|s| s.store_entries(view_id)).into_iter().map(|e| e.key).collect()
}

fn demo_keys(export: &ViewExport) -> Vec<String> {
    export.store.iter().flatten().filter(|e| e.is_demo()).map(|e| e.key.clone()).collect()
}

#[tokio::test]
async fn example_data_stays_until_a_connection_feeds_the_view() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let preset = inbox_preset();
    let demo = demo_keys(&preset);
    assert!(demo.contains(&"inbox".to_string()) && demo.contains(&"inbox/msg/demo:1".to_string()), "{demo:?}");
    assert!(!demo.contains(&"prefs".to_string()));

    // No connection yet: everything is imported, the example data remembered.
    assert!(import(&h, &ws, "v1", &preset, true).ok);
    let all = keys(&h, "v1");
    assert!(demo.iter().all(|k| all.contains(k)) && all.contains(&"prefs".to_string()));
    let remembered = h.view("v1").demo_data.expect("example data remembered");
    assert_eq!(remembered.keys.len(), demo.len());
    // A copy keeps it marked as example data.
    let copy = h.app.orch.read(|s| catalog::export_view(s, "v1", true)).unwrap();
    assert_eq!(demo_keys(&copy).len(), demo.len());

    // The user changed one example entry: theirs now, kept.
    h.app
        .orch
        .commit(|_| {
            Ok(Some(Commit {
                writes: vec![Write::SetStoreValue { view_id: "v1".into(), key: "inbox/msg/demo:2".into(), value: json!({ "mine": true }), at: "2099-01-01T00:00:00.000Z".into() }],
                ..Default::default()
            }))
        })
        .unwrap();

    // A connection that does not report new e-mails does not feed this view.
    let mut drive = mail_connector(&ws, "c-drive");
    drive.service.as_mut().unwrap().products = vec!["drive".into()];
    publish(&h, drive);
    assert!(h.view("v1").demo_data.is_some());

    // Connecting a mailbox clears the example data.
    let mut events = h.app.orch.subscribe();
    let mut mail = mailbox(&h, &ws, "c-mail");
    assert!(h.view("v1").demo_data.is_none(), "an active mailbox clears it at once");
    let left = keys(&h, "v1");
    assert_eq!(left, vec!["inbox/msg/demo:2".to_string(), "prefs".to_string()]);
    let mut changed = Vec::new();
    while let Ok(envelope) = events.try_recv() {
        if let DomainEvent::ViewStoreChanged { key, .. } = envelope.event {
            changed.push(key);
        }
    }
    assert_eq!(changed.len(), demo.len() - 1, "open canvases are told: {changed:?}");

    // Once only: a later connection changes nothing.
    mail.updated_at = "2026-12-10T08:00:00.000Z".into();
    publish(&h, mail);
    assert_eq!(keys(&h, "v1"), left);
    h.close().await;
}

#[tokio::test]
async fn a_paused_connection_is_not_real_data_and_resuming_it_is() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let mut mail = mailbox(&h, &ws, "c-mail");
    mail.paused = true;
    publish(&h, mail.clone());
    assert!(import(&h, &ws, "v1", &inbox_preset(), true).ok);
    assert!(h.view("v1").demo_data.is_some());
    mail.paused = false;
    publish(&h, mail);
    assert!(h.view("v1").demo_data.is_none());
    assert_eq!(keys(&h, "v1"), vec!["prefs".to_string()]);
    h.close().await;
}

#[tokio::test]
async fn with_a_connection_already_there_no_example_data_is_imported() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    mailbox(&h, &ws, "c-mail");
    let preset = inbox_preset();
    assert!(import(&h, &ws, "v1", &preset, true).ok);
    assert_eq!(keys(&h, "v1"), vec!["prefs".to_string()]);
    assert!(h.view("v1").demo_data.is_none());

    // A connection the view may not use does not count.
    let (other, _) = h.setup_workspace("Perso").await;
    assert!(import(&h, &other, "v2", &preset, true).ok);
    assert_eq!(keys(&h, "v2").len(), demo_keys(&preset).len() + 1);
    h.close().await;
}

#[tokio::test]
async fn allowing_a_mailbox_to_the_view_clears_its_example_data() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    assert!(import(&h, &ws, "v1", &inbox_preset(), true).ok);
    let only_none = h.dispatch(json!({ "type": "view.connections.set", "viewId": "v1", "access": { "mode": "only", "connectorIds": [] } }));
    assert!(only_none.ok, "{only_none:?}");
    mailbox(&h, &ws, "c-mail");
    assert!(h.view("v1").demo_data.is_some(), "the view may not use it");
    let allow = h.dispatch(json!({ "type": "view.connections.set", "viewId": "v1", "access": { "mode": "only", "connectorIds": ["c-mail"] } }));
    assert!(allow.ok, "{allow:?}");
    assert!(h.view("v1").demo_data.is_none());
    assert_eq!(keys(&h, "v1"), vec!["prefs".to_string()]);
    h.close().await;
}

#[tokio::test]
async fn a_completed_task_clears_the_example_data() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    assert!(import(&h, &ws, "v1", &inbox_preset(), true).ok);
    let save = h.dispatch(json!({
        "type": "view.task.save", "viewId": "v1", "author": "user",
        "task": { "id": "sum", "label": "Résumé", "instructions": "Summarize.", "input": {},
                  "outputKey": "summary", "trigger": { "kind": "manual" }, "model": { "mode": "fast" } }
    }));
    assert!(save.ok, "{save:?}");
    let reply = beseem_server::actions::run_task(&h.app.orch, "v1", "sum", json!({}), std::time::Duration::from_secs(10)).await.unwrap();
    assert_eq!(reply.status, Some(RunStatus::Completed));
    assert!(h.view("v1").demo_data.is_none());
    let left = keys(&h, "v1");
    assert!(left.contains(&"prefs".to_string()) && left.contains(&"summary".to_string()), "{left:?}");
    assert!(!left.iter().any(|k| k.contains("demo") || k == "inbox"), "{left:?}");
    h.close().await;
}

#[tokio::test]
async fn a_view_made_from_a_preset_is_upgraded_in_place_and_keeps_its_data() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let mut old = inbox_preset();
    old.view.html = "<p>ancienne</p>".into();
    old.view.tasks.truncate(1);
    old.view.tasks[0].instructions = "Anciennes consignes.".into();
    assert!(import(&h, &ws, "v1", &old, true).ok);
    h.app.orch.commit(|_| Ok(Some(Commit { writes: vec![Write::SetStoreValue { view_id: "v1".into(), key: "inbox/msg/real".into(), value: json!({"id": "real"}), at: "2026-12-09T10:00:00Z".into() }], ..Default::default() }))).unwrap();
    let before = h.app.orch.read(|s| s.store_entries("v1")).len();

    let version = catalog::upgrade_view(&h.app.orch, "v1", "priority-inbox").unwrap();
    let preset = inbox_preset();
    let view = h.view("v1");
    assert_eq!((version, view.current_version), (2, 2));
    assert_eq!(h.version_html("v1", 2), preset.view.html);
    assert_eq!(h.app.orch.read(|s| s.versions("v1"))[1].label(), "2.0", "an upgrade is a major change");
    assert_eq!(view.tasks.len(), preset.view.tasks.len());
    assert_eq!(view.tasks[0].definition.instructions, preset.view.tasks[0].instructions);
    assert_eq!(h.app.orch.read(|s| s.store_entries("v1")).len(), before, "the data stays");
    assert!(catalog::upgrade_view(&h.app.orch, "v1", "nope").is_err());
    assert!(catalog::upgrade_view(&h.app.orch, "missing", "priority-inbox").is_err());
    h.close().await;
}
