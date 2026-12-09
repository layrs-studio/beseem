//! The Google connector against a local fake of Google's sign-in and APIs.

mod common;

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use beseem_core::*;
use beseem_server::connectors::service::CallRequest;
use beseem_server::services::google::{Endpoints, GoogleConfig};
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const REFRESH: &str = "rt-secret-123";

#[derive(Default)]
struct Fake {
    valid_token: String,
    refreshes: usize,
    refuse_refresh: bool,
    sent: Vec<String>,
    events: Vec<Value>,
    ranges: Vec<String>,
    revoked: Vec<String>,
    /// Calendar events changed since the last check, and the `updatedMin` asked.
    changed: Vec<Value>,
    updated_min: Vec<String>,
    /// Drive changes after page token "p1".
    drive_changes: Vec<Value>,
    /// The account signed in (empty: compta@exemple.fr).
    account: String,
}
type Shared = Arc<Mutex<Fake>>;

fn authorized(fake: &Shared, headers: &HeaderMap) -> bool {
    let token = fake.lock().unwrap().valid_token.clone();
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(format!("Bearer {token}").as_str())
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": { "message": "Invalid Credentials" } }))).into_response()
}

async fn token(State(fake): State<Shared>, Form(form): Form<HashMap<String, String>>) -> Response {
    let mut fake = fake.lock().unwrap();
    match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") if form.get("code").map(String::as_str) == Some("code-1") && form.contains_key("code_verifier") => {
            fake.valid_token = "at-1".into();
            Json(json!({
                "access_token": "at-1", "expires_in": 3600, "refresh_token": REFRESH,
                "scope": "openid https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose https://www.googleapis.com/auth/drive.readonly https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/documents https://www.googleapis.com/auth/spreadsheets https://www.googleapis.com/auth/calendar.events",
            }))
            .into_response()
        }
        Some("refresh_token") if form.get("refresh_token").map(String::as_str) == Some(REFRESH) && !fake.refuse_refresh => {
            fake.refreshes += 1;
            fake.valid_token = format!("at-{}", fake.refreshes + 1);
            Json(json!({ "access_token": fake.valid_token, "expires_in": 3600 })).into_response()
        }
        _ => (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant" }))).into_response(),
    }
}

async fn revoke(State(fake): State<Shared>, Form(form): Form<HashMap<String, String>>) -> StatusCode {
    fake.lock().unwrap().revoked.push(form.get("token").cloned().unwrap_or_default());
    StatusCode::OK
}

async fn userinfo(State(fake): State<Shared>, headers: HeaderMap) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    let account = fake.lock().unwrap().account.clone();
    Json(json!({ "email": if account.is_empty() { "compta@exemple.fr".to_string() } else { account } })).into_response()
}

async fn messages(State(fake): State<Shared>, headers: HeaderMap) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    Json(json!({ "messages": [{ "id": "m1" }, { "id": "m2" }] })).into_response()
}

fn b64url(text: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
}

async fn message(State(fake): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    let subject = if id == "m1" { "Facture F-118" } else { "Réunion" };
    Json(json!({
        "id": id, "threadId": format!("t-{id}"), "snippet": "Bonjour &amp; merci",
        "labelIds": if id == "m1" { json!(["UNREAD", "INBOX"]) } else { json!(["INBOX"]) },
        "payload": {
            "mimeType": "multipart/mixed",
            "headers": [{ "name": "From", "value": "Anne <anne@exemple.fr>" }, { "name": "Subject", "value": subject }, { "name": "Date", "value": "Tue, 24 Nov 2026 09:12:00 +0100" }],
            "parts": [
                { "mimeType": "text/html", "filename": "", "body": { "data": b64url("<p>Montant&nbsp;: 1 240 €</p><script>steal()</script>") } },
                { "mimeType": "application/pdf", "filename": "facture.pdf", "body": { "attachmentId": "a1" } },
            ],
        },
    }))
    .into_response()
}

async fn send(State(fake): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(body["raw"].as_str().unwrap()).unwrap();
    fake.lock().unwrap().sent.push(String::from_utf8(raw).unwrap());
    Json(json!({ "id": "s1", "threadId": "t1" })).into_response()
}

async fn spreadsheet(State(fake): State<Shared>, headers: HeaderMap) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    Json(json!({ "sheets": [{ "properties": { "title": "Budget 2026" } }] })).into_response()
}

async fn values(State(fake): State<Shared>, headers: HeaderMap, Path((_, range)): Path<(String, String)>) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    fake.lock().unwrap().ranges.push(range.clone());
    Json(json!({ "range": range, "values": [["Poste", "Montant"], ["Loyer", "1200"]] })).into_response()
}

async fn add_event(State(fake): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    fake.lock().unwrap().events.push(body);
    Json(json!({ "id": "e1", "htmlLink": "https://calendar.google.com/e1" })).into_response()
}

async fn changed_events(State(fake): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    let mut fake = fake.lock().unwrap();
    fake.updated_min.push(q.get("updatedMin").cloned().unwrap_or_default());
    Json(json!({ "items": fake.changed })).into_response()
}

async fn start_token(State(fake): State<Shared>, headers: HeaderMap) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    Json(json!({ "startPageToken": "p1" })).into_response()
}

async fn changes(State(fake): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !authorized(&fake, &headers) {
        return unauthorized();
    }
    let fake = fake.lock().unwrap();
    let list = if q.get("pageToken").map(String::as_str) == Some("p1") { fake.drive_changes.clone() } else { vec![] };
    let next = if list.is_empty() { q.get("pageToken").cloned().unwrap_or_default() } else { "p2".into() };
    Json(json!({ "changes": list, "newStartPageToken": next })).into_response()
}

async fn start_fake() -> (String, Shared) {
    let fake: Shared = Arc::default();
    let app = Router::new()
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .route("/userinfo", get(userinfo))
        .route("/gmail/v1/users/me/messages", get(messages))
        .route("/gmail/v1/users/me/messages/send", post(send))
        .route("/gmail/v1/users/me/messages/{id}", get(message))
        .route("/sheets/v4/spreadsheets/{id}", get(spreadsheet))
        .route("/sheets/v4/spreadsheets/{id}/values/{range}", get(values))
        .route("/calendar/v3/calendars/primary/events", post(add_event).get(changed_events))
        .route("/drive/v3/changes/startPageToken", get(start_token))
        .route("/drive/v3/changes", get(changes))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, fake)
}

fn query(url: &str) -> HashMap<String, String> {
    reqwest::Url::parse(url).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_signs_in_once_and_runs_its_actions_without_showing_tokens() {
    let (base, fake) = start_fake().await;
    // A client allowed Google's restricted scopes (assessed by Google, or the user's own).
    let h = harness_config(|c| c.google = Some(GoogleConfig { client_id: "cid".into(), client_secret: "cs".into(), endpoints: Endpoints::under(&base), restricted: true })).await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();

    // The consent page: PKCE, offline access, the products' scopes.
    let products: Vec<String> = ["gmail", "drive", "calendar"].map(String::from).to_vec();
    let url = service.google_authorize(&ws, &products, None, None, "http://127.0.0.1:9/oauth/google").unwrap();
    let q = query(&url);
    assert_eq!((q["code_challenge_method"].as_str(), q["access_type"].as_str(), q["client_id"].as_str()), ("S256", "offline", "cid"));
    assert_eq!(q["prompt"], "consent select_account", "the user may pick another account");
    assert!(q["scope"].contains("gmail.readonly") && q["scope"].contains("calendar.events"));
    let google = service.google_callback(&q["state"], "code-1").await.unwrap();
    assert!(service.google_callback(&q["state"], "code-1").await.is_err(), "a sign-in answer is used once");
    let account = google.service.clone().unwrap();
    assert_eq!((account.account.as_str(), account.products.len()), ("compta@exemple.fr", 3));
    assert_eq!(google.manifest.actions.len(), 16);

    let call = |action: &str, input: Value| {
        service.call(CallRequest {
            connector_id: google.id.clone(),
            workspace_id: ws.clone(),
            action_id: action.into(),
            input,
            caller: "view:v".into(),
            idempotency_key: None,
            repair_in: Some("v".into()),
        })
    };

    let found = call("gmail_search", json!({ "query": "is:unread" })).await.unwrap();
    let mails = found.output.unwrap();
    assert_eq!((mails[0]["subject"].as_str(), mails[0]["unread"].as_bool(), mails[0]["snippet"].as_str()), (Some("Facture F-118"), Some(true), Some("Bonjour & merci")));
    let read = call("gmail_read", json!({ "id": "m1" })).await.unwrap().output.unwrap();
    assert_eq!((read["text"].as_str(), read["attachments"].clone()), (Some("Montant : 1 240 €"), json!(["facture.pdf"])));
    // Each e-mail opens in Gmail, in the account connected.
    let link = |id: &str| format!("https://mail.google.com/mail/u/?authuser=compta%40exemple.fr#all/{id}");
    let thread = mails[0]["threadId"].as_str().or(mails[0]["id"].as_str()).unwrap().to_string();
    assert_eq!(mails[0]["webLink"].as_str(), Some(link(&thread).as_str()));
    assert!(read["webLink"].as_str().is_some_and(|l| l.starts_with("https://mail.google.com/mail/u/?authuser=compta%40exemple.fr#all/")));
    let links = call("gmail_links", json!({ "mails": [{ "id": "m9" }] })).await.unwrap().output.unwrap();
    assert_eq!(links, json!([{ "id": "m9", "webLink": link("m9") }]));

    // Sending waits for the user's approval, then goes; nothing can sneak into the headers.
    let refused = call("gmail_send", json!({ "to": "anne@exemple.fr", "subject": "Règlement", "body": "Bonjour" })).await.unwrap();
    assert_eq!(refused.code.as_deref(), Some("needs_approval"));
    service.approve(&google.id, &[], &["gmail_send".into(), "calendar_create".into()]).unwrap();

    // Sending a mail is confirmed every time by default: the call waits for the card.
    assert_eq!(service.connector(&google.id).unwrap().confirm_each, vec!["gmail_send".to_string()]);
    let (svc, app) = (&service, &h.app);
    let answer = |accept: bool| async move {
        let pending = loop {
            if let Some(c) = app.orch.read(|s| s.pending_confirmations()).into_iter().next() {
                break c;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        assert_eq!((pending.action_id.as_str(), pending.input["to"].as_str()), ("gmail_send", Some("anne@exemple.fr")));
        svc.answer_confirmation(&pending.id, accept).unwrap();
        pending.id
    };
    let (sent, card) = tokio::join!(call("gmail_send", json!({ "to": "anne@exemple.fr", "subject": "Règlement", "body": "Bonjour" })), answer(true));
    assert_eq!(sent.unwrap().output.unwrap()["sent"], json!(true));
    assert_eq!(h.app.orch.read(|s| s.confirmation(&card)).unwrap().status, ConfirmationStatus::Confirmed);
    let (no, _) = tokio::join!(call("gmail_send", json!({ "to": "anne@exemple.fr", "subject": "Encore", "body": "x" })), answer(false));
    assert_eq!(no.unwrap().code.as_deref(), Some("confirmation_refused"));
    assert_eq!(fake.lock().unwrap().sent.len(), 1, "a refused mail does not go");

    // A caller that gives up (the AI's tool call timed out) withdraws its card.
    let seen = async {
        loop {
            if let Some(c) = h.app.orch.read(|s| s.pending_confirmations()).into_iter().next() {
                break c.id;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let (gave_up, late) =
        tokio::join!(tokio::time::timeout(std::time::Duration::from_millis(300), call("gmail_send", json!({ "to": "anne@exemple.fr", "subject": "x", "body": "x" }))), seen);
    assert!(gave_up.is_err());
    assert!(h.app.orch.read(|s| s.pending_confirmations()).is_empty());
    assert_eq!(h.app.orch.read(|s| s.confirmation(&late)).unwrap().status, ConfirmationStatus::Expired);
    assert!(service.answer_confirmation(&late, true).is_err(), "too late: nothing runs");
    assert_eq!(fake.lock().unwrap().sent.len(), 1);

    // The user turns it off: sending goes at once.
    service.set_confirm_each(&google.id, "gmail_send", false).unwrap();
    assert!(service.set_confirm_each(&google.id, "gmail_search", true).is_err(), "only writing actions");
    let injected = call("gmail_send", json!({ "to": "anne@exemple.fr\r\nBcc: espion@exemple.fr", "subject": "x", "body": "x" })).await.unwrap();
    assert_eq!(injected.status, ConnectorRunStatus::Failed);
    {
        let fake = fake.lock().unwrap();
        assert_eq!(fake.sent.len(), 1);
        assert!(fake.sent[0].contains("To: anne@exemple.fr\r\n") && fake.sent[0].contains("Subject: =?UTF-8?B?UsOoZ2xlbWVudA==?="), "{}", fake.sent[0]);
        assert!(fake.sent[0].contains("Qm9uam91cg=="));
    }

    // Two calls at once with the same key: one mail goes, both get its result.
    let keyed = || {
        service.call(CallRequest {
            connector_id: google.id.clone(),
            workspace_id: ws.clone(),
            action_id: "gmail_send".into(),
            input: json!({ "to": "anne@exemple.fr", "subject": "Relance", "body": "Bonjour" }),
            caller: "view:v".into(),
            idempotency_key: Some("relance-1".into()),
            repair_in: None,
        })
    };
    let (first, second) = tokio::join!(keyed(), keyed());
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.run_id, second.run_id);
    assert_eq!(second.output.unwrap()["sent"], json!(true));
    assert_eq!(fake.lock().unwrap().sent.len(), 2, "the keyed mail went once");

    // An expired access token is renewed with the vault's refresh token, once.
    fake.lock().unwrap().valid_token = "expired-elsewhere".into();
    let sheet = call("sheets_read", json!({ "id": "s1" })).await.unwrap();
    assert_eq!(sheet.output.unwrap()["rows"][1], json!(["Loyer", "1200"]));
    {
        let fake = fake.lock().unwrap();
        assert_eq!((fake.refreshes, fake.ranges.clone()), (1, vec!["'Budget 2026'".to_string()]));
    }

    let event = call("calendar_create", json!({ "title": "Point compta", "start": "2026-12-01T14:00", "end": "2026-12-01T15:00", "attendees": ["anne@exemple.fr"] })).await.unwrap();
    assert_eq!(event.output.unwrap()["id"], "e1");
    let body = fake.lock().unwrap().events[0].clone();
    assert_eq!((body["summary"].as_str(), body["start"]["dateTime"].as_str()), (Some("Point compta"), Some("2026-12-01T14:00:00")));
    assert!(body["start"]["timeZone"].is_string());

    // No token in the event log; the refresh token lives in the vault only.
    let log = serde_json::to_string(&h.app.orch.events_after(0, 100_000).unwrap()).unwrap();
    assert!(!log.contains(REFRESH) && !log.contains("at-1") && !log.contains("at-2"));
    assert_eq!(h.app.logins.vault().unwrap().read_service_token(&google.id).unwrap().as_deref().map(String::as_str), Some(REFRESH));

    // Access withdrawn at Google: the connector asks for a new sign-in, no repair turn.
    {
        let mut fake = fake.lock().unwrap();
        fake.refuse_refresh = true;
        fake.valid_token = "gone".into();
    }
    let gone = call("gmail_search", json!({})).await.unwrap();
    assert_eq!((gone.code.as_deref(), gone.repair_run_id), (Some("service_reconnect"), None));
    assert!(service.connector(&google.id).unwrap().service.unwrap().needs_reconnect);

    // Signing in again keeps the approvals.
    fake.lock().unwrap().refuse_refresh = false;
    let again = query(&service.google_authorize(&ws, &products, Some(google.id.clone()), None, "http://127.0.0.1:9/oauth/google").unwrap());
    assert_eq!(again["login_hint"], "compta@exemple.fr", "the account signed in again");
    let renewed = service.google_callback(&again["state"], "code-1").await.unwrap();
    assert_eq!(renewed.id, google.id);
    assert!(!renewed.service.unwrap().needs_reconnect);
    assert_eq!(renewed.approved_writes.len(), 2);

    service.remove(&google.id).await.unwrap();
    assert_eq!(fake.lock().unwrap().revoked, vec![REFRESH.to_string()]);
    assert!(h.app.logins.vault().unwrap().read_service_token(&google.id).unwrap().is_none());
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_restricted_scopes_gmail_and_all_of_drive_are_never_asked() {
    let (base, _fake) = start_fake().await;
    let h = harness_config(|c| c.google = Some(GoogleConfig { client_id: "cid".into(), client_secret: "cs".into(), endpoints: Endpoints::under(&base), restricted: false })).await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    assert_eq!(service.google.products(), ["drive", "calendar"]);
    let gmail: Vec<String> = vec!["gmail".into()];
    assert_eq!(service.google_authorize(&ws, &gmail, None, None, "http://127.0.0.1:9/oauth/google").unwrap_err().to_string(), "unknown_product");
    let products: Vec<String> = ["drive", "calendar"].map(String::from).to_vec();
    let scope = query(&service.google_authorize(&ws, &products, None, None, "http://127.0.0.1:9/oauth/google").unwrap())["scope"].clone();
    assert!(scope.contains("drive.file") && scope.contains("documents") && scope.contains("spreadsheets") && scope.contains("calendar.events"), "{scope}");
    assert!(!scope.contains("gmail") && !scope.contains("drive.readonly"), "{scope}");
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_ai_asks_for_google_with_a_card_once_and_not_when_connected() {
    let (base, _fake) = start_fake().await;
    let h = harness_config(|c| c.google = Some(GoogleConfig { client_id: "cid".into(), client_secret: "cs".into(), endpoints: Endpoints::under(&base), restricted: false })).await;
    let (ws, _) = h.setup_workspace("Compta").await;
    assert!(h.create_view(&ws, "v1", "r1", "Mes mails de fournisseurs [google]").ok);
    h.wait_run("r1", RunStatus::Completed).await;
    // One card for the mailbox, one for Google's calendar.
    let cards: Vec<Message> = h.items("v1").into_iter().filter(|i| i.kind == ItemKind::ServiceRequest).filter_map(|i| i.message).collect();
    let card = |provider: &str| cards.iter().find(|m| m.params["provider"] == provider).expect("a card").clone();
    assert_eq!((card("google").key.as_str(), card("google").params["products"].as_str()), ("service.request", "calendar"));
    assert_eq!(card("mail").params["products"].as_str(), "mail");

    let products: Vec<String> = ["calendar"].map(String::from).to_vec();
    let q = query(&h.app.connectors.google_authorize(&ws, &products, None, None, "http://127.0.0.1:9/oauth/google").unwrap());
    h.app.connectors.google_callback(&q["state"], "code-1").await.unwrap();
    assert!(h.create_view(&ws, "v2", "r2", "Encore Google [google]").ok);
    h.wait_run("r2", RunStatus::Completed).await;
    let google_card = |i: &Item| i.kind == ItemKind::ServiceRequest && i.message.as_ref().is_some_and(|m| m.params["provider"] == "google");
    assert!(!h.items("v2").iter().any(google_card), "already connected: no card");
    h.close().await;
}

/// A provider whose every turn runs the same tool calls, keeping their answers.
struct Scripted {
    calls: Vec<(&'static str, Value)>,
    results: Arc<Mutex<Vec<String>>>,
}

impl beseem_server::providers::ProviderAdapter for Scripted {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Claude
    }
    fn models(&self, _: &Account) -> Vec<beseem_core::rpc::ModelOption> {
        vec![]
    }
    fn run_turn(&self, input: beseem_server::providers::TurnInput) -> tokio::sync::mpsc::Receiver<beseem_server::providers::ProviderEvent> {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let (calls, results) = (self.calls.clone(), self.results.clone());
        tokio::spawn(async move {
            for (name, args) in calls {
                let out = input.toolkit.call(name, args).await;
                results.lock().unwrap().push(format!("{} {}", if out.is_error { "ERR" } else { "OK" }, out.text));
            }
            let _ = tx.send(beseem_server::providers::ProviderEvent::Completed).await;
        });
        rx
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn several_google_accounts_and_the_ai_asks_for_another_one() {
    let (base, fake) = start_fake().await;
    let results = Arc::new(Mutex::new(Vec::new()));
    let calls = vec![
        ("service_request", json!({ "provider": "google", "products": ["calendar"], "reason": "Agenda." })),
        ("service_request", json!({ "provider": "google", "products": ["calendar"], "reason": "Agenda perso.", "another": true })),
        ("connector_list", json!({})),
    ];
    let adapter: Arc<dyn beseem_server::providers::ProviderAdapter> = Arc::new(Scripted { calls, results: results.clone() });
    let h = harness_config(|c| {
        c.google = Some(GoogleConfig { client_id: "cid".into(), client_secret: "cs".into(), endpoints: Endpoints::under(&base), restricted: false });
        c.adapters = Some(HashMap::from([(ProviderKind::Claude, adapter.clone()), (ProviderKind::Codex, adapter)]));
    })
    .await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    let products: Vec<String> = vec!["calendar".into()];
    let cards = |h: &Harness| h.items("v1").into_iter().filter(|i| i.kind == ItemKind::ServiceRequest).map(|i| i.id).collect::<Vec<_>>();
    let turn = |from: usize| results.lock().unwrap()[from..].to_vec();

    // Nothing connected: a card (and the one for another account).
    assert!(h.create_view(&ws, "v1", "r1", "Agenda").ok);
    h.drain().await;
    assert_eq!(cards(&h), ["r1:service:google", "r1:service:google:another"]);

    // The first account, connected from the view's card.
    let q = query(&service.google_authorize(&ws, &products, None, Some("v1".into()), "http://127.0.0.1:9/oauth/google").unwrap());
    let pro = service.google_callback(&q["state"], "code-1").await.unwrap();
    assert_eq!(pro.name, "Google · compta@exemple.fr");
    assert_eq!(h.view("v1").connector_access, ConnectorAccess::All, "a view using every connection stays so");

    // The view now uses only the connections the user picks: none yet.
    assert!(h.dispatch(json!({ "type": "view.connections.set", "viewId": "v1", "access": { "mode": "only", "connectorIds": [] } })).ok);
    assert!(h.send("v1", "r2", "Encore").ok);
    h.drain().await;
    let second = turn(3);
    assert!(second[0].contains("not for this view") && second[0].contains("compta@exemple.fr") && second[0].contains(&pro.id), "{}", second[0]);
    assert!(second[1].starts_with("OK A card now asks"), "another account, even with one connected: {}", second[1]);
    assert!(second[2].contains("1 other connection(s)") && !second[2].contains(&pro.id), "{}", second[2]);
    assert!(cards(&h).contains(&"r2:service:google:another".to_string()) && !cards(&h).contains(&"r2:service:google".to_string()));

    // A second account, from that card: a new connection, allowed for the view that asked.
    fake.lock().unwrap().account = "perso@exemple.fr".into();
    let q = query(&service.google_authorize(&ws, &products, None, Some("v1".into()), "http://127.0.0.1:9/oauth/google").unwrap());
    let perso = service.google_callback(&q["state"], "code-1").await.unwrap();
    assert_ne!(perso.id, pro.id);
    assert_eq!(perso.name, "Google · perso@exemple.fr");
    assert_eq!(h.view("v1").connector_access, ConnectorAccess::Only { connector_ids: vec![perso.id.clone()] });

    assert!(h.send("v1", "r3", "Et maintenant").ok);
    h.drain().await;
    let third = turn(6);
    assert!(third[0].starts_with("OK Google is already connected"), "{}", third[0]);
    assert!(third[0].contains("perso@exemple.fr") && third[0].contains("compta@exemple.fr (connector") && third[0].contains("not allowed for this view"), "{}", third[0]);
    let listed: Value = serde_json::from_str(third[2].trim_start_matches("OK ").split("\n1 other").next().unwrap()).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!((listed[0]["id"].as_str(), listed[0]["account"].as_str()), (Some(perso.id.as_str()), Some("perso@exemple.fr")));

    // Each account signs in again on its own, keeping its id.
    fake.lock().unwrap().account = String::new();
    let q = query(&service.google_authorize(&ws, &products, Some(pro.id.clone()), None, "http://127.0.0.1:9/oauth/google").unwrap());
    assert_eq!(service.google_callback(&q["state"], "code-1").await.unwrap().id, pro.id);
    assert_eq!(service.for_workspace(&ws).len(), 2);
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calendar_and_drive_changes_start_the_tasks_listening_to_them() {
    let (base, fake) = start_fake().await;
    let h = harness_config(|c| c.google = Some(GoogleConfig { client_id: "cid".into(), client_secret: "cs".into(), endpoints: Endpoints::under(&base), restricted: false })).await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    let products: Vec<String> = ["drive", "calendar"].map(String::from).to_vec();
    let q = query(&service.google_authorize(&ws, &products, None, None, "http://127.0.0.1:9/oauth/google").unwrap());
    let google = service.google_callback(&q["state"], "code-1").await.unwrap();
    assert_eq!(google.events(), vec!["calendar.changed", "drive.changed"]);
    assert!(h.create_view(&ws, "v1", "r1", "Agenda").ok);
    h.drain().await;
    for (id, event) in [("agenda", "calendar.changed"), ("fichiers", "drive.changed")] {
        let result = h.dispatch(json!({
            "type": "view.task.save", "viewId": "v1", "author": "ai",
            "task": { "id": id, "label": id, "instructions": "x", "outputKey": id,
                      "trigger": { "kind": "connector_event", "connectorId": google.id, "event": event }, "model": { "mode": "fast" } }
        }));
        assert!(result.ok, "{result:?}");
    }

    // First check: where things are now, nothing reported.
    assert_eq!(service.check_events().await, 0);
    assert_eq!(h.app.orch.read(|s| s.connector_cursor(&google.id, "drive.changed")).as_deref(), Some("p1"));
    assert!(fake.lock().unwrap().updated_min.is_empty(), "the calendar is not asked the first time");

    {
        let mut fake = fake.lock().unwrap();
        fake.changed = vec![json!({ "id": "e7", "summary": "Point compta", "status": "confirmed", "updated": "2026-12-08T10:00:00Z", "start": { "dateTime": "2026-12-09T14:00:00+01:00" }, "end": { "dateTime": "2026-12-09T15:00:00+01:00" } })];
        fake.drive_changes = vec![json!({ "fileId": "f1", "time": "2026-12-08T10:01:00Z", "file": { "name": "Budget 2027", "mimeType": "application/vnd.google-apps.spreadsheet", "modifiedTime": "2026-12-08T10:01:00Z" } })];
    }
    assert_eq!(service.check_events().await, 2);
    assert_eq!(fake.lock().unwrap().updated_min.len(), 1);
    let runs = h.app.orch.read(|s| s.last_task_runs("v1"));
    let first = |task: &str| runs.iter().find(|r| r.task_id.as_deref() == Some(task)).unwrap().task_input.as_ref().unwrap()["events"][0]["data"].clone();
    assert_eq!((first("agenda")["title"].as_str(), first("agenda")["start"].as_str()), (Some("Point compta"), Some("2026-12-09T14:00:00+01:00")));
    assert_eq!((first("fichiers")["name"].as_str(), first("fichiers")["type"].as_str()), (Some("Budget 2027"), Some("spreadsheet")));
    assert_eq!(h.app.orch.read(|s| s.connector_cursor(&google.id, "drive.changed")).as_deref(), Some("p2"));

    // The same calendar change seen again (the time window overlaps): reported once.
    assert_eq!(service.check_events().await, 0);
    h.close().await;
}
