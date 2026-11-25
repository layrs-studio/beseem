mod common;

use beseem_core::*;
use common::*;
use serde_json::json;

#[tokio::test]
async fn a_command_dispatched_twice_is_replayed() {
    let h = harness().await;
    let command = json!({ "type": "workspace.create", "commandId": "c1", "workspaceId": "w1", "name": "Perso" });
    let first = h.dispatch(command.clone());
    let second = h.dispatch(command);
    assert!(first.ok && !first.replayed);
    assert!(second.ok && second.replayed);
    assert_eq!(h.app.orch.read(|s| s.workspaces()).len(), 1);
    h.close().await;
}

#[tokio::test]
async fn rejections_are_recorded_and_replayed() {
    let h = harness().await;
    h.dispatch(json!({ "type": "workspace.create", "workspaceId": "w1", "name": "Vide" }));
    let command = json!({ "type": "view.create", "commandId": "v", "viewId": "v1", "runId": "r1", "workspaceId": "w1", "need": "Congés" });
    let first = h.dispatch(command.clone());
    let again = h.dispatch(command);
    assert_eq!(first.code.as_deref(), Some("no_account"));
    assert!(again.replayed && again.code.as_deref() == Some("no_account"));
    assert!(h.app.orch.view("v1").is_none());
    h.close().await;
}

#[tokio::test]
async fn invalid_commands_are_rejected_without_panicking() {
    let h = harness().await;
    let result = h.dispatch(json!({ "type": "view.create", "commandId": "x" }));
    assert_eq!(result.code.as_deref(), Some("invalid_command"));
    h.close().await;
}

#[tokio::test]
async fn a_view_is_built_from_a_need() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    assert!(h.create_view(&ws, "v1", "r1", "Préparer mes 1:1 de la semaine").ok);
    h.drain().await;
    let view = h.view("v1");
    assert_eq!((view.current_version, view.latest_version, view.status), (1, 1, ViewStatus::Idle));
    assert_eq!(view.provider_sessions.len(), 1);
    assert!(h.version_html("v1", 1).contains("Préparer mes 1:1"));
    assert_eq!(h.run("r1").status, RunStatus::Completed);
    let stored = h.app.orch.read(|s| s.store_entries("v1"));
    assert_eq!(stored[0].value, json!("Préparer mes 1:1 de la semaine"));
    let kinds: Vec<ItemKind> = h.items("v1").iter().map(|i| i.kind).collect();
    assert_eq!(kinds[0], ItemKind::UserMessage);
    assert!(kinds.contains(&ItemKind::ViewChange) && kinds.contains(&ItemKind::AssistantMessage));
    assert!(h.items("v1").iter().all(|i| !i.streaming));
    h.close().await;
}

#[tokio::test]
async fn messages_sent_during_a_turn_are_queued_and_a_turn_can_be_stopped() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Lente [slow]");
    h.wait_run("r1", RunStatus::Running).await;
    h.send("v1", "r2", "Ajoute un filtre");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(h.run("r2").status, RunStatus::Queued);

    assert!(h.dispatch(json!({ "type": "run.interrupt", "runId": "r1" })).ok);
    h.drain().await;
    assert_eq!((h.run("r1").status, h.run("r1").error), (RunStatus::Interrupted, None));
    assert_eq!(h.run("r2").status, RunStatus::Completed);
    let view = h.view("v1");
    assert_eq!((view.status, view.current_version), (ViewStatus::Idle, 1));
    h.close().await;
}

#[tokio::test]
async fn a_queued_turn_can_be_cancelled_before_it_runs() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "[slow]");
    h.wait_run("r1", RunStatus::Running).await;
    h.send("v1", "r2", "Plus tard");
    h.dispatch(json!({ "type": "run.interrupt", "runId": "r2" }));
    assert_eq!(h.run("r2").status, RunStatus::Cancelled);
    h.dispatch(json!({ "type": "run.interrupt", "runId": "r1" }));
    h.drain().await;
    assert!(h.items("v1").iter().filter(|i| i.run_id == "r2").all(|i| i.kind == ItemKind::UserMessage));
    h.close().await;
}

#[tokio::test]
async fn a_failed_turn_is_reported_on_the_view() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Casse [fail]");
    h.drain().await;
    assert_eq!(h.run("r1").error, Some(Message::raw("Simulated failure.")));
    assert_eq!(h.view("v1").status, ViewStatus::Error);
    assert!(h.items("v1").iter().any(|i| i.kind == ItemKind::Error));
    h.close().await;
}

#[tokio::test]
async fn restoring_a_version_creates_a_new_one() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Première");
    h.drain().await;
    h.send("v1", "r2", "Seconde");
    h.drain().await;
    assert_eq!(h.view("v1").current_version, 2);
    assert!(h.dispatch(json!({ "type": "view.restoreVersion", "viewId": "v1", "version": 1 })).ok);
    let view = h.view("v1");
    assert_eq!((view.current_version, view.latest_version), (3, 3));
    assert_eq!(h.version_html("v1", 3), h.version_html("v1", 1));
    let authors: Vec<VersionAuthor> = h.app.orch.read(|s| s.versions("v1")).iter().map(|v| v.author).collect();
    assert_eq!(authors, vec![VersionAuthor::Ai, VersionAuthor::Ai, VersionAuthor::User]);
    h.close().await;
}

#[tokio::test]
async fn workspaces_only_use_their_attributed_accounts() {
    let h = harness().await;
    let (_, perso_account) = h.setup_workspace("Perso").await;
    let (travail, travail_account) = h.setup_workspace("Travail").await;
    h.dispatch(json!({ "type": "workspace.setAccounts", "workspaceId": travail, "accountIds": [travail_account], "defaultModel": null }));
    let result = h.dispatch(json!({
        "type": "view.create", "viewId": "v1", "runId": "r1", "workspaceId": travail, "need": "Congés",
        "modelSelection": { "accountId": perso_account, "model": "" }
    }));
    assert_eq!(result.code.as_deref(), Some("account_not_in_workspace"));
    h.close().await;
}

#[tokio::test]
async fn a_removed_account_falls_back_to_the_workspace_model() {
    let h = harness().await;
    let (ws, account) = h.setup_workspace("Travail").await;
    h.app.accounts.add("second", ProviderKind::Codex, "Autre").await.unwrap();
    h.dispatch(json!({ "type": "workspace.setAccounts", "workspaceId": ws, "accountIds": [account, "second"], "defaultModel": { "accountId": account, "model": "" } }));
    h.dispatch(json!({ "type": "view.create", "viewId": "v1", "runId": "r1", "workspaceId": ws, "need": "Notes", "modelSelection": { "accountId": "second", "model": "" } }));
    h.drain().await;
    assert!(h.app.accounts.remove("second").unwrap());
    assert!(h.send("v1", "r2", "Encore").ok);
    assert_eq!(h.run("r2").model_selection.account_id, account);
    h.close().await;
}

#[tokio::test]
async fn stop_settles_a_run_left_running_without_a_live_turn() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Notes");
    h.drain().await;
    let run = h.run("r1");
    h.app
        .orch
        .commit(|_| Ok(Some(beseem_server::orchestrator::Commit::events(vec![DomainEvent::RunUpserted { run: Run { status: RunStatus::Running, completed_at: None, ..run } }]))))
        .unwrap();
    assert!(h.dispatch(json!({ "type": "run.interrupt", "runId": "r1" })).ok);
    h.wait_run("r1", RunStatus::Interrupted).await;
    h.close().await;
}

#[tokio::test]
async fn reconcile_settles_runs_whose_effect_is_gone_and_leaves_live_ones() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "[slow]");
    h.wait_run("r1", RunStatus::Running).await;
    h.send("v1", "r2", "Ensuite");
    let worker = h.app.worker.clone();
    assert_eq!(h.app.executor.reconcile(|k| worker.status_of(k)), 0);
    h.app.orch.db().lock().execute("DELETE FROM outbox WHERE dedupe_key = 'run.start:r2'", []).unwrap();
    assert_eq!(h.app.executor.reconcile(|k| worker.status_of(k)), 1);
    assert_eq!(h.run("r2").status, RunStatus::Interrupted);
    h.dispatch(json!({ "type": "run.interrupt", "runId": "r1" }));
    h.drain().await;
    h.close().await;
}

#[tokio::test]
async fn a_turn_running_when_the_process_died_is_settled_at_restart() {
    let dir = tempfile::tempdir().unwrap();
    let config = || {
        let mut c = beseem_server::AppConfig::new(dir.path().to_path_buf());
        c.fake_providers = true;
        c.worker_poll = std::time::Duration::from_millis(20);
        c
    };
    {
        let first = beseem_server::App::new(config()).unwrap();
        first.start().await.unwrap();
        first.accounts.add("a1", ProviderKind::Claude, "Test").await.unwrap();
        first.orch.dispatch(json!({ "type": "workspace.create", "commandId": "w", "workspaceId": "w1", "name": "Travail" }));
        first.orch.dispatch(json!({ "type": "view.create", "commandId": "v", "viewId": "v1", "runId": "r1", "workspaceId": "w1", "need": "Notes" }));
        first.worker.drain(std::time::Duration::from_secs(10)).await.unwrap();
        first.stop().await;
        // Leave the database as a crash would: r1 running with its effect leased, r2 queued.
        let run = first.orch.run("r1").unwrap();
        first
            .orch
            .commit(|_| Ok(Some(beseem_server::orchestrator::Commit::events(vec![DomainEvent::RunUpserted { run: Run { status: RunStatus::Running, completed_at: None, ..run } }]))))
            .unwrap();
        first.orch.db().lock().execute("UPDATE outbox SET status = 'leased' WHERE dedupe_key = 'run.start:r1'", []).unwrap();
        first.orch.dispatch(json!({ "type": "view.sendMessage", "commandId": "m", "viewId": "v1", "runId": "r2", "text": "Ensuite" }));
    }

    let second = beseem_server::App::new(config()).unwrap();
    second.start().await.unwrap();
    second.worker.drain(std::time::Duration::from_secs(10)).await.unwrap();
    let r1 = second.orch.run("r1").unwrap();
    assert_eq!((r1.status, r1.error), (RunStatus::Interrupted, Some(Message::new("run.interrupted_by_restart"))));
    assert_eq!(second.orch.run("r2").unwrap().status, RunStatus::Completed);
    assert_eq!(second.orch.view("v1").unwrap().status, ViewStatus::Idle);
    second.stop().await;
}

#[tokio::test]
async fn only_one_beseem_runs_per_data_folder() {
    let dir = tempfile::tempdir().unwrap();
    let first = beseem_server::App::new(beseem_server::AppConfig::new(dir.path().to_path_buf())).unwrap();
    let second = beseem_server::App::new(beseem_server::AppConfig::new(dir.path().to_path_buf()));
    let error = second.err().expect("second instance refused");
    assert!(error.downcast_ref::<beseem_server::app::AlreadyRunning>().is_some(), "{error}");
    drop(first);
    assert!(beseem_server::App::new(beseem_server::AppConfig::new(dir.path().to_path_buf())).is_ok());
}

#[tokio::test]
async fn rows_written_before_translatable_messages_still_load() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Casse [fail]");
    h.drain().await;
    {
        let conn = h.app.orch.db().lock();
        conn.execute("UPDATE runs SET data = json_set(data, '$.error', 'Ancien texte') WHERE id = 'r1'", []).unwrap();
        conn.execute("UPDATE items SET data = json_remove(data, '$.message')", []).unwrap();
    }
    assert_eq!(h.run("r1").error, Some(Message::raw("Ancien texte")));
    let items = h.items("v1");
    assert!(!items.is_empty() && items.iter().all(|i| i.message.is_none()));
    h.close().await;
}

#[tokio::test]
async fn a_message_sent_during_a_turn_steers_it() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Une vue [listening]");
    h.wait_run("r1", RunStatus::Running).await;
    assert!(h.send("v1", "r2", "Plutôt en vert").ok);
    h.wait_run("r1", RunStatus::Completed).await;
    // The message was taken by the running turn: its own run is settled, never started.
    assert_eq!(h.run("r2").status, RunStatus::Completed);
    let items = h.items("v1");
    let prompt = items.iter().position(|i| i.id == "r2:prompt").expect("the message stays in the conversation");
    let answer = items.iter().position(|i| i.run_id == "r1" && i.text == "Noted: Plutôt en vert").expect("answered in the turn");
    assert!(prompt < answer);
    h.drain().await;
    assert_eq!(h.view("v1").status, ViewStatus::Idle);
    assert_eq!(h.run("r2").started_at, h.run("r2").completed_at);
    h.close().await;
}

#[tokio::test]
async fn a_message_for_another_model_waits_for_its_turn() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Travail").await;
    h.create_view(&ws, "v1", "r1", "Une vue [listening]");
    h.wait_run("r1", RunStatus::Running).await;
    let other = h.app.accounts.add("acc-other", ProviderKind::Claude, "Autre").await.unwrap();
    let accounts: Vec<String> = h.app.orch.read(|s| s.workspace(&ws)).unwrap().account_ids.into_iter().chain([other.id.clone()]).collect();
    assert!(h.dispatch(json!({ "type": "workspace.setAccounts", "workspaceId": ws, "accountIds": accounts })).ok);
    assert!(h.dispatch(json!({ "type": "view.sendMessage", "viewId": "v1", "runId": "r2", "text": "Avec l'autre compte",
                               "modelSelection": { "accountId": other.id, "model": "" } })).ok);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert_eq!((h.run("r1").status, h.run("r2").status), (RunStatus::Running, RunStatus::Queued));
    assert!(h.dispatch(json!({ "type": "run.interrupt", "runId": "r1" })).ok);
    h.wait_run("r2", RunStatus::Completed).await;
    h.close().await;
}
