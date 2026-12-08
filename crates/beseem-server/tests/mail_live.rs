//! The mailbox connector against a real mailbox. Ignored by default; run with
//! `BESEEM_LIVE_MAIL_ADDRESS_FILE` and `BESEEM_LIVE_MAIL_PASSWORD_FILE` (files holding the
//! address and an app password) and `cargo test --test mail_live -- --ignored --nocapture`.
//! It only writes to the mailbox itself: one e-mail sent to its own address, one draft.

mod common;

use beseem_core::*;
use beseem_server::connectors::service::CallRequest;
use beseem_server::services::mail::MailInput;
use common::*;
use serde_json::{json, Value};
use std::time::Duration;

fn from_file(var: &str) -> String {
    let path = std::env::var(var).unwrap_or_else(|_| panic!("{var} is not set"));
    std::fs::read_to_string(path).unwrap().trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a real mailbox"]
async fn a_real_mailbox_searches_reads_drafts_sends_and_feeds_a_source() {
    let address = from_file("BESEEM_LIVE_MAIL_ADDRESS_FILE");
    let password = from_file("BESEEM_LIVE_MAIL_PASSWORD_FILE");
    let input = |password: &str| MailInput { address: address.clone(), password: password.into(), ..Default::default() };
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Test").await;
    let service = h.app.connectors.clone();

    let refused = service.mail_connect(&ws, &input("aaaabbbbccccdddd"), None).await.unwrap_err();
    println!("wrong password: {refused}");
    assert_eq!(refused.to_string(), "mail_refused");

    let started = std::time::Instant::now();
    let connector = service.mail_connect(&ws, &input(&password), None).await.unwrap();
    println!("connected in {:?}", started.elapsed());
    service.approve(&connector.id, &[], &["mail_draft".into(), "mail_send".into()]).unwrap();
    service.set_confirm_each(&connector.id, "mail_send", false).unwrap();
    let call = |action: &str, input: Value| {
        service.call(CallRequest {
            connector_id: connector.id.clone(),
            workspace_id: ws.clone(),
            action_id: action.into(),
            input,
            caller: "view:test".into(),
            idempotency_key: None,
            repair_in: None,
        })
    };
    let ok = |o: beseem_server::connectors::service::CallOutcome| {
        assert_eq!(o.status, ConnectorRunStatus::Completed, "{:?}", o.error);
        o.output.unwrap_or(Value::Null)
    };

    let marker = format!("bsm{}", chrono::Utc::now().timestamp());
    let subject = format!("Beseem test {marker} — réunion d'été");
    let body = "Bonjour,\n\nCeci est un test de Beseem : accents éàç, rien à faire.\n";

    let started = std::time::Instant::now();
    let any = ok(call("mail_search", json!({ "query": "newer_than:30d", "max": 5 })).await.unwrap());
    println!("recent search: {} e-mails in {:?}", any.as_array().unwrap().len(), started.elapsed());

    println!("draft: {}", ok(call("mail_draft", json!({ "to": address, "subject": format!("{subject} (brouillon)"), "body": body })).await.unwrap()));
    println!("send: {}", ok(call("mail_send", json!({ "to": address, "subject": subject, "body": body })).await.unwrap()));

    // Gmail's own syntax, with accents.
    let mut found = Value::Null;
    for _ in 0..30 {
        found = ok(call("mail_search", json!({ "query": format!("subject:{marker} été in:inbox") })).await.unwrap());
        if !found.as_array().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let first = found.as_array().unwrap().first().cloned().expect("the e-mail sent arrived");
    println!("found: subject={} from={} unread={} snippet={:?}", first["subject"], first["from"], first["unread"], first["snippet"]);
    assert_eq!(first["subject"].as_str(), Some(subject.as_str()));

    let read = ok(call("mail_read", json!({ "id": first["id"] })).await.unwrap());
    println!("read: subject={} to={} text={:?}", read["subject"], read["to"], read["text"]);
    assert!(read["text"].as_str().unwrap().contains("accents éàç"));

    // The same search as a source.
    let source = h
        .app
        .sources
        .define(
            &ws,
            SourceDefinition {
                id: "test".into(),
                label: "Test".into(),
                connector_id: connector.id.clone(),
                action_id: "mail_search".into(),
                input: json!({ "query": format!("subject:{marker}") }),
                shape: SourceShape::List,
                fields: vec!["subject".into(), "from".into()],
                key: Some("id".into()),
                every_minutes: 15,
            },
        )
        .unwrap();
    assert_eq!(source.status, SourceStatus::New);
    let synced = h.app.sources.sync(&ws, "test").await.unwrap();
    println!("source: status={:?} items={} error={:?}", synced.status, synced.item_count, synced.last_error);
    assert_eq!(synced.status, SourceStatus::Ready);
    println!("source data: {}", h.app.sources.read(&ws, "test").unwrap().1.unwrap());
    h.close().await;
}
