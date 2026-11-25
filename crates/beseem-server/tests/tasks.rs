mod common;

use beseem_core::decide::Write;
use beseem_core::*;
use beseem_server::actions::{self, ActionOutcome};
use beseem_server::orchestrator::Commit;
use chrono::TimeZone;
use common::*;
use serde_json::{json, Value};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

/// A built view "v1" in a new workspace; returns the workspace id.
async fn built_view(h: &Harness) -> String {
    let (ws, _) = h.setup_workspace("Travail").await;
    assert!(h.create_view(&ws, "v1", "r1", "Mails").ok);
    h.drain().await;
    ws
}

fn save_task(h: &Harness, view: &str, id: &str, instructions: &str, trigger: Value, input: Value) {
    let result = h.dispatch(json!({
        "type": "view.task.save", "viewId": view, "author": "user",
        "task": { "id": id, "label": "Tâche", "instructions": instructions, "input": input,
                  "outputKey": format!("{id}/{{documentId}}"), "trigger": trigger, "model": { "mode": "fast" } }
    }));
    assert!(result.ok, "{result:?}");
}

fn set_store(h: &Harness, view: &str, key: &str, value: Value) {
    let (view, key) = (view.to_string(), key.to_string());
    h.app
        .orch
        .commit(|_| {
            Ok(Some(Commit {
                writes: vec![Write::SetStoreValue { view_id: view.clone(), key: key.clone(), value, at: "2026-11-25T10:00:00.000Z".into() }],
                ..Default::default()
            }))
        })
        .unwrap();
}

#[tokio::test]
async fn a_task_runs_in_the_background_and_saves_its_result() {
    let h = harness().await;
    built_view(&h).await;
    let items_before = h.items("v1").len();
    save_task(&h, "v1", "summarize", "Summarize the email.", json!({ "kind": "manual" }), json!({ "documentId": "string" }));

    let reply = actions::run_task(&h.app.orch, "v1", "summarize", json!({ "documentId": "m1" }), WAIT).await.unwrap();
    assert_eq!((reply.status, reply.error.clone()), (Some(RunStatus::Completed), None));
    assert!(reply.value.as_str().unwrap().contains("m1"), "{:?}", reply.value);
    let stored = h.app.orch.read(|s| s.store_entries("v1"));
    assert!(stored.iter().any(|e| e.key == "summarize/m1"));
    // Outside the conversation: no timeline item, the view's status untouched.
    assert_eq!(h.items("v1").len(), items_before);
    assert_eq!(h.view("v1").status, ViewStatus::Idle);
    let runs = h.app.orch.read(|s| s.last_task_runs("v1"));
    assert_eq!(runs.len(), 1);
    assert_eq!((runs[0].kind, runs[0].model_selection.model.as_str()), (RunKind::Task, FAST_MODEL));
    h.close().await;
}

#[tokio::test]
async fn a_task_that_saves_no_result_fails() {
    let h = harness().await;
    built_view(&h).await;
    save_task(&h, "v1", "lazy", "Do nothing [no result]", json!({ "kind": "manual" }), json!({}));
    let reply = actions::run_task(&h.app.orch, "v1", "lazy", json!({}), WAIT).await.unwrap();
    assert_eq!(reply.status, Some(RunStatus::Failed));
    assert_eq!(reply.error.unwrap().key, "run.task_no_result");
    assert_eq!(h.view("v1").status, ViewStatus::Idle);
    h.close().await;
}

#[tokio::test]
async fn a_running_task_does_not_block_the_conversation() {
    let h = harness().await;
    built_view(&h).await;
    save_task(&h, "v1", "slow", "Take your time [slow]", json!({ "kind": "manual" }), json!({}));
    assert!(h.dispatch(json!({ "type": "view.task.run", "viewId": "v1", "taskId": "slow", "runId": "t1" })).ok);
    h.wait_run("t1", RunStatus::Running).await;
    h.send("v1", "r2", "Ajoute une colonne");
    h.wait_run("r2", RunStatus::Completed).await;
    assert_eq!(h.run("t1").status, RunStatus::Running);
    assert!(h.dispatch(json!({ "type": "run.interrupt", "runId": "t1" })).ok);
    h.wait_run("t1", RunStatus::Interrupted).await;
    assert_eq!(h.view("v1").status, ViewStatus::Idle);
    h.close().await;
}

#[tokio::test]
async fn scheduled_tasks_run_once_per_slot() {
    let h = harness().await;
    built_view(&h).await;
    save_task(&h, "v1", "hourly", "Refresh.", json!({ "kind": "interval", "minutes": 60 }), json!({}));
    save_task(&h, "v1", "morning", "Digest.", json!({ "kind": "daily", "time": "08:00" }), json!({}));
    save_task(&h, "v1", "evening", "Digest.", json!({ "kind": "daily", "time": "18:00" }), json!({}));
    let ten = chrono::Local.with_ymd_and_hms(2026, 11, 25, 10, 0, 0).unwrap();
    assert_eq!(h.app.schedule_tasks(ten), 2, "hourly + morning are due, evening is not");
    assert_eq!(h.app.schedule_tasks(ten + chrono::Duration::minutes(5)), 0, "same slots");
    assert_eq!(h.app.schedule_tasks(ten + chrono::Duration::hours(1)), 1, "next hour");
    h.drain().await;
    let runs = h.app.orch.read(|s| s.task_runs_since("v1", "2000"));
    assert_eq!(runs, 3);
    h.close().await;
}

#[tokio::test]
async fn views_call_only_the_actions_they_declared_and_the_user_allowed() {
    let h = harness().await;
    let ws = built_view(&h).await;
    assert!(h.create_view(&ws, "v2", "r2", "Fiche client").ok);
    h.drain().await;
    set_store(&h, "v1", "summaries/m1", json!("Arcadia conteste la facture"));
    set_store(&h, "v1", "private", json!("secret"));
    save_task(&h, "v1", "summarize", "Summarize.", json!({ "kind": "manual" }), json!({ "documentId": "string" }));
    for action in [
        json!({ "id": "client_emails", "label": "Mails", "implementation": { "kind": "store_prefix", "prefix": "summaries/" } }),
        json!({ "id": "summarize", "label": "Résumer", "input": { "documentId": "string" }, "implementation": { "kind": "task", "taskId": "summarize" } }),
    ] {
        assert!(h.dispatch(json!({ "type": "view.action.save", "viewId": "v1", "action": action })).ok);
    }
    let call = |action: &str, input: Value| h.app.orch.read(|s| actions::resolve(s, "v2", "v1", action, &input));

    let undeclared = call("client_emails", json!({})).unwrap_err().to_string();
    assert!(undeclared.contains("action_use"), "{undeclared}");
    assert!(h.dispatch(json!({ "type": "view.link.add", "viewId": "v2", "targetViewId": "v1", "actionId": "client_emails" })).ok);
    let ActionOutcome::Value(Value::Array(entries)) = call("client_emails", json!({})).unwrap() else { panic!() };
    assert_eq!(entries.len(), 1, "only what the action exposes");
    assert_eq!(entries[0]["value"], "Arcadia conteste la facture");

    assert!(h.dispatch(json!({ "type": "view.link.add", "viewId": "v2", "targetViewId": "v1", "actionId": "summarize" })).ok);
    let not_allowed = call("summarize", json!({ "documentId": "m1" })).unwrap_err().to_string();
    assert!(not_allowed.contains("not allowed"), "{not_allowed}");
    assert!(h.dispatch(json!({ "type": "view.link.approve", "viewId": "v2", "targetViewId": "v1", "actionId": "summarize", "approved": true })).ok);
    assert!(call("summarize", json!({})).unwrap_err().to_string().contains("Invalid input"));
    let ActionOutcome::RunTask { view_id, task_id, input } = call("summarize", json!({ "documentId": "m1" })).unwrap() else { panic!() };
    let reply = actions::run_task(&h.app.orch, &view_id, &task_id, input, WAIT).await.unwrap();
    assert_eq!(reply.status, Some(RunStatus::Completed));

    // Another workspace never reaches these actions.
    let (other_ws, _) = h.setup_workspace("Perso").await;
    assert!(h.create_view(&other_ws, "v3", "r3", "Perso").ok);
    h.drain().await;
    let foreign = h.app.orch.read(|s| actions::resolve(s, "v3", "v1", "client_emails", &json!({})));
    assert!(foreign.unwrap_err().to_string().contains("not another view of this workspace"));
    h.close().await;
}
