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
    assert_eq!(results[0], "OK Saved as version 1.0.");
    assert_eq!(results[1], "OK Saved as version 1.1.");
    assert!(results[2].starts_with("ERR") && results[2].contains("more than once"), "{}", results[2]);
    assert!(results[3].starts_with("ERR") && results[3].contains("not found"), "{}", results[3]);
    let read: Value = serde_json::from_str(results[7].trim_start_matches("OK ")).unwrap();
    assert_eq!(read["title"], "Absences de l'équipe");
    assert_eq!(read["currentVersion"], "1.1");
    assert_eq!(read["promptDock"], "right");
    assert_eq!(read["storeKeys"], json!(["équipe"]));
    assert_eq!(read["html"], "<h1>Absences</h1><p>A</p><p>A</p>");
    let view = h.view("v1");
    assert_eq!((view.latest_version, view.layout.prompt_dock), (2, PromptDock::Right));
    h.close().await;
}

#[tokio::test]
async fn the_model_says_whether_a_version_is_a_major_or_a_minor_change() {
    let edit = |change: Value| json!({ "edits": [{ "old_string": "</p>", "new_string": "!</p>" }], "summary": "s", "change": change });
    let (adapters, results, _) = scripted(vec![
        ("view_write", json!({ "html": "<p>a</p>", "summary": "first", "change": "major" })),
        ("view_edit", edit(json!("minor"))),
        ("view_edit", json!({ "edits": [{ "old_string": "</p>", "new_string": "?</p>" }], "summary": "no change given" })),
        ("view_write", json!({ "html": "<main><p>b</p></main>", "summary": "redesign", "change": "major" })),
        ("view_edit", edit(json!("Minor"))),
        ("view_edit", edit(json!("huge"))),
    ]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Notes");
    h.drain().await;
    let results = results.lock().unwrap().clone();
    assert_eq!(results[..5], ["OK Saved as version 1.0.", "OK Saved as version 1.1.", "OK Saved as version 1.2.", "OK Saved as version 2.0.", "OK Saved as version 2.1."]);
    assert!(results[5].starts_with("ERR") && results[5].contains("major"), "{}", results[5]);
    let versions = h.app.orch.read(|s| s.versions("v1"));
    let labels: Vec<(u32, String)> = versions.iter().map(|v| (v.version, v.label())).collect();
    assert_eq!(labels, [(1, "1.0".into()), (2, "1.1".into()), (3, "1.2".into()), (4, "2.0".into()), (5, "2.1".into())], "the sequence stays");
    assert_eq!((h.view("v1").current_version, h.view("v1").latest_version), (5, 5));

    // Restoring is a minor step from the latest version, whatever version comes back.
    let restored = h.dispatch(json!({ "type": "view.restoreVersion", "commandId": "rv", "viewId": "v1", "version": 1 }));
    assert!(restored.ok, "{restored:?}");
    let last = h.app.orch.read(|s| s.versions("v1")).pop().unwrap();
    assert_eq!((last.version, last.label(), last.restored_from), (6, "2.2".to_string(), Some(1)));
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

#[tokio::test]
async fn the_ai_defines_tasks_and_keeps_a_model_the_user_chose() {
    let define = json!({
        "id": "summarize", "label": "Résumer", "instructions": "Summarize the email.",
        "input": { "documentId": "string" }, "output_key": "summaries/{documentId}", "trigger": { "kind": "manual" }
    });
    let (adapters, results, _) = scripted(vec![("task_define", define), ("task_result", json!({ "value": 1 }))]);
    let h = harness_with(Some(adapters)).await;
    let (ws, account) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Mails");
    h.drain().await;
    let task = h.view("v1").tasks[0].clone();
    assert_eq!((task.definition.model.clone(), task.updated_by), (TaskModel::Fast, Author::Ai));
    let unknown = results.lock().unwrap()[1].clone();
    assert!(unknown.starts_with("ERR") && unknown.contains("Unknown tool"), "builder runs cannot save task results: {unknown}");

    // The user picks a model in the view settings; the AI then rewrites the task without one.
    let mut definition = task.definition.clone();
    definition.model = TaskModel::Custom { selection: ModelSelection { account_id: account.clone(), model: "sonnet".into() } };
    assert!(h.dispatch(json!({ "type": "view.task.save", "viewId": "v1", "author": "user", "task": definition })).ok);
    h.send("v1", "r2", "Change les consignes");
    h.drain().await;
    let task = h.view("v1").tasks[0].clone();
    assert_eq!(task.updated_by, Author::Ai);
    assert_eq!(task.definition.model, TaskModel::Custom { selection: ModelSelection { account_id: account, model: "sonnet".into() } });
    h.close().await;
}

#[tokio::test]
async fn the_ai_asks_for_a_login_and_never_sees_its_secrets() {
    let (adapters, results, _) = scripted(vec![
        ("login_request", json!({ "site": "https://www.Portail.exemple.fr/login", "label": "Portail fournisseurs", "reason": "Lire vos factures." })),
        ("login_request", json!({ "site": "pas un site", "label": "x", "reason": "x" })),
        ("login_list", json!({})),
        ("login_request", json!({ "site": "portail.exemple.fr", "label": "Portail", "reason": "Encore." })),
        ("login_request", json!({ "site": "portail.exemple.fr", "label": "Portail (Anne)", "reason": "Le compte d'Anne.", "another": true })),
    ]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Factures");
    h.drain().await;
    let first = results.lock().unwrap().clone();
    assert!(first[0].starts_with("OK A card now asks"), "{}", first[0]);
    assert!(first[1].starts_with("ERR"), "{}", first[1]);
    let listed: Value = serde_json::from_str(first[2].trim_start_matches("OK ")).unwrap();
    assert_eq!(listed[0]["site"], "portail.exemple.fr");
    assert_eq!(listed[0]["status"], "requested");
    let login_id = listed[0]["id"].as_str().unwrap().to_string();
    assert!(first[3].starts_with("OK A card already asks"), "{}", first[3]);
    assert!(first[4].starts_with("OK A card already asks"), "another account waits for the card already shown: {}", first[4]);
    let cards: Vec<Item> = h.items("v1").into_iter().filter(|i| i.kind == ItemKind::LoginRequest).collect();
    assert_eq!(cards.len(), 1, "no duplicate card");
    let card = cards[0].clone();
    assert_eq!(card.message.unwrap().params["loginId"], login_id);

    // The user fills the card.
    let saved = h
        .app
        .logins
        .save(beseem_server::logins::LoginInput {
            login_id: Some(login_id.clone()),
            label: "Portail fournisseurs".into(),
            domain: "portail.exemple.fr".into(),
            workspace_ids: vec![ws.clone()],
            username: Some("alex.secret-user@corp.example".into()),
            password: Some("Tr0ub4dor&3-very-secret".into()),
            totp: Some("otpauth://totp/P:moi?secret=JBSWY3DPEHPK3PXP".into()),
        })
        .unwrap();
    assert_eq!(saved.status, SiteLoginStatus::Ready);
    assert_eq!((saved.secrets.username, saved.secrets.password, saved.secrets.totp), (true, true, true));
    assert_eq!(saved.reason, "Lire vos factures.");

    // Nothing secret in the event log, the records, the timeline or what the AI reads.
    let events = serde_json::to_string(&h.app.orch.events_after(0, 100_000).unwrap()).unwrap();
    let records = serde_json::to_string(&h.app.orch.read(|s| (s.logins(), s.items("v1", 500)))).unwrap();
    for secret in ["Tr0ub4dor", "alex.secret-user", "JBSWY3DPEHPK3PXP"] {
        assert!(!events.contains(secret) && !records.contains(secret), "{secret} leaked");
    }

    // Next turn: the site is connected, no new card.
    h.send("v1", "r2", "Et maintenant ?");
    h.drain().await;
    let second = results.lock().unwrap().clone();
    assert!(second[5].starts_with("OK Already connected") && second[5].contains("another: true"), "{}", second[5]);
    // Another account on the same site: a second login, with its own card.
    assert!(second[9].starts_with("OK A card now asks"), "{}", second[9]);
    assert!(second[9].contains(&login_id), "the first login is listed: {}", second[9]);
    let logins: Vec<SiteLogin> = h.app.orch.read(|s| s.logins()).into_iter().filter(|l| l.domain == "portail.exemple.fr").collect();
    assert_eq!(logins.len(), 2);
    let anne = logins.iter().find(|l| l.id != login_id).unwrap();
    assert_eq!((anne.label.as_str(), anne.status), ("Portail (Anne)", SiteLoginStatus::Requested));
    assert_eq!(h.items("v1").iter().filter(|i| i.kind == ItemKind::LoginRequest).count(), 2);

    assert!(h.app.logins.decline(&login_id).is_err(), "only a request can be declined");
    h.app.logins.remove(&login_id).unwrap();
    assert!(!h.app.logins.vault().unwrap().secrets(&login_id).password);
    assert!(h.app.orch.read(|s| s.login(&login_id)).is_none());
    h.close().await;
}

#[tokio::test]
async fn a_login_needs_a_password_and_a_known_workspace() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let input = |password: Option<&str>, workspace: &str| beseem_server::logins::LoginInput {
        label: "Intranet".into(),
        domain: "intranet.exemple.fr".into(),
        workspace_ids: vec![workspace.into()],
        password: password.map(str::to_string),
        ..Default::default()
    };
    assert_eq!(h.app.logins.save(input(None, &ws)).unwrap_err().to_string(), "password_required");
    assert_eq!(h.app.logins.save(input(Some("pw"), "ws-unknown")).unwrap_err().to_string(), "invalid_workspace");
    let login = h.app.logins.save(input(Some("pw"), &ws)).unwrap();
    // Changing the label keeps the password.
    let renamed = h.app.logins.save(beseem_server::logins::LoginInput { login_id: Some(login.id.clone()), label: "Intranet RH".into(), ..input(None, &ws) }).unwrap();
    assert!(renamed.secrets.password);
    assert_eq!(renamed.label, "Intranet RH");
    h.close().await;
}

#[tokio::test]
async fn a_declined_site_is_not_asked_again_in_its_view() {
    let (adapters, results, _) = scripted(vec![("login_request", json!({ "site": "intranet.exemple.fr", "label": "Intranet", "reason": "Lire les plannings." }))]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Plannings");
    h.drain().await;
    let login = h.app.orch.read(|s| s.logins()).remove(0);
    h.app.logins.decline(&login.id).unwrap();
    h.send("v1", "r2", "Et l'intranet ?");
    h.drain().await;
    let out = results.lock().unwrap().clone();
    assert!(out[1].starts_with("OK The user declined"), "{}", out[1]);
    assert_eq!(h.items("v1").iter().filter(|i| i.kind == ItemKind::LoginRequest).count(), 1);
    // Another view may still ask.
    h.create_view(&ws, "v2", "r3", "Autre");
    h.drain().await;
    assert_eq!(h.items("v2").iter().filter(|i| i.kind == ItemKind::LoginRequest).count(), 1);
    assert_eq!(h.app.orch.read(|s| s.login(&login.id)).unwrap().status, SiteLoginStatus::Requested);
    h.close().await;
}

#[tokio::test]
async fn a_task_keeps_its_own_records_under_its_result_key() {
    let define = json!({
        "id": "trier", "label": "Trier", "instructions": "Trie les messages.",
        "output_key": "inbox", "trigger": { "kind": "manual" }
    });
    let (adapters, results, _) = scripted(vec![
        ("task_define", define),
        ("store_set", json!({ "key": "inbox/msg/1", "value": { "priority": 1 } })),
        ("store_set", json!({ "key": "other", "value": 1 })),
        ("store_list", json!({ "prefix": "inbox/", "keys_only": true })),
        ("task_result", json!({ "value": { "new": 1 } })),
    ]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Messages");
    h.drain().await;
    assert!(h.dispatch(json!({ "type": "view.task.run", "viewId": "v1", "taskId": "trier", "runId": "t1" })).ok);
    h.drain().await;
    let task_turn = results.lock().unwrap()[5..].to_vec();
    assert!(task_turn[1].starts_with("OK"), "{}", task_turn[1]);
    assert!(task_turn[2].starts_with("ERR") && task_turn[2].contains("under \"inbox/\""), "{}", task_turn[2]);
    let listed: Value = serde_json::from_str(task_turn[3].trim_start_matches("OK ")).unwrap();
    assert_eq!(listed.as_array().unwrap().iter().map(|e| e["key"].as_str().unwrap()).collect::<Vec<_>>(), vec!["inbox/msg/1"]);
    assert!(listed[0].get("value").is_none(), "keys only");
    assert!(task_turn[4].starts_with("OK"), "{}", task_turn[4]);
    let stored: Vec<String> = h.app.orch.read(|s| s.store_entries("v1")).into_iter().map(|e| e.key).collect();
    assert!(stored.contains(&"inbox".to_string()) && stored.contains(&"inbox/msg/1".to_string()));
    h.close().await;
}

#[tokio::test]
async fn a_view_lists_and_runs_only_the_connections_it_may_use() {
    let script = "connector({ name: 'Portail', start: 'https://portail.exemple.fr/', hosts: ['portail.exemple.fr'], \
                  actions: { invoices: { kind: 'read', label: 'Factures', description: 'x', run() { return []; } } } })";
    let (adapters, results, _) = scripted(vec![
        ("connector_list", json!({})),
        ("connector_run", json!({ "id": "connector_a", "action": "invoices" })),
        ("connector_read", json!({ "id": "connector_a" })),
        ("source_list", json!({})),
        ("source_read", json!({ "id": "from_a" })),
        ("connector_save", json!({ "script": script })),
    ]);
    let h = harness_with(Some(adapters)).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    for id in ["connector_a", "connector_b"] {
        let saved = h
            .app
            .connectors
            .save(beseem_server::connectors::service::SaveRequest { connector_id: Some(id.into()), view_id: None, workspace_id: ws.clone(), login_id: None, script: script.into(), author: "user".into() })
            .unwrap();
        h.app.connectors.set_paused(&saved.id, true).unwrap();
    }
    let source = SourceDefinition {
        id: "from_a".into(),
        label: "A".into(),
        connector_id: "connector_a".into(),
        action_id: "invoices".into(),
        input: json!({}),
        shape: SourceShape::List,
        fields: vec![],
        key: None,
        every_minutes: 60,
    };
    h.app.sources.define(&ws, source).unwrap();
    // The view is created with every connection, then limited to B.
    h.create_view(&ws, "v1", "r1", "Factures");
    h.drain().await;
    let first = results.lock().unwrap().clone();
    assert!(first[0].contains("connector_a") && first[0].contains("connector_b") && !first[0].contains("not allowed"), "{}", first[0]);
    assert!(first[1].contains("paused"), "{}", first[1]);
    assert!(first[3].contains("from_a"), "{}", first[3]);
    // A connector its own AI saved is one it may use (all of them here).
    assert_eq!(h.view("v1").connector_access, ConnectorAccess::All);

    assert!(h.dispatch(json!({ "type": "view.connections.set", "viewId": "v1", "access": { "mode": "only", "connectorIds": ["connector_b"] } })).ok);
    h.send("v1", "r2", "Encore");
    h.drain().await;
    let second = results.lock().unwrap()[6..].to_vec();
    assert!(!second[0].contains("connector_a") && second[0].contains("connector_b"), "{}", second[0]);
    assert!(second[0].contains("other connection(s) of the workspace are not allowed for this view"), "{}", second[0]);
    for refused in [&second[1], &second[2], &second[4]] {
        assert!(refused.starts_with("ERR") && refused.contains("may not use"), "{refused}");
    }
    assert!(!second[3].contains("from_a") && second[3].contains("1 other source"), "{}", second[3]);
    // The connector saved in this turn is allowed for the view at once.
    let saved = second[5].trim_start_matches("OK Saved connector ").split(' ').next().unwrap().to_string();
    let access = h.view("v1").connector_access;
    assert!(access.allows(&saved) && access.allows("connector_b") && !access.allows("connector_a"), "{access:?}");
    h.close().await;
}
