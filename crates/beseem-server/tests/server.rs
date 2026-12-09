mod common;

use beseem_server::tools::ViewToolkit;
use beseem_server::{serve, ServeOptions};
use common::*;
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

async fn start(h: &Harness) -> beseem_server::RunningServer {
    serve(h.app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await.unwrap()
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    next: i64,
    frames: Vec<Value>,
}

impl Client {
    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.ws.send(Message::Text(json!({ "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let frame: Value = match tokio::time::timeout(Duration::from_secs(5), self.ws.next()).await.unwrap().unwrap().unwrap() {
                Message::Text(t) => serde_json::from_str(&t).unwrap(),
                _ => continue,
            };
            if frame["type"] == "response" && frame["id"] == id {
                assert_eq!(frame["ok"], true, "{frame}");
                return frame["result"].clone();
            }
            self.frames.push(frame);
        }
    }

    /// A call whose answer may be an error: the whole response frame.
    async fn call_raw(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.ws.send(Message::Text(json!({ "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let frame: Value = match tokio::time::timeout(Duration::from_secs(5), self.ws.next()).await.unwrap().unwrap().unwrap() {
                Message::Text(t) => serde_json::from_str(&t).unwrap(),
                _ => continue,
            };
            if frame["type"] == "response" && frame["id"] == id {
                return frame;
            }
            self.frames.push(frame);
        }
    }

    /// Reads pushes for a while.
    async fn collect(&mut self, wait: Duration) {
        let deadline = tokio::time::Instant::now() + wait;
        while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(deadline, self.ws.next()).await {
            self.frames.push(serde_json::from_str(&t).unwrap());
        }
    }

    fn event_types(&self) -> Vec<String> {
        self.frames
            .iter()
            .filter(|f| f["kind"] == "event")
            .map(|f| f["envelope"]["event"]["type"].as_str().unwrap().to_string())
            .collect()
    }
}

async fn connect(server: &beseem_server::RunningServer, origin: Option<&str>) -> Result<Client, tokio_tungstenite::tungstenite::Error> {
    connect_with(&server.url, &server.token, origin).await
}

async fn connect_with(url: &str, token: &str, origin: Option<&str>) -> Result<Client, tokio_tungstenite::tungstenite::Error> {
    let mut request = format!("{}/ws?token={token}", url.replace("http", "ws")).into_client_request().unwrap();
    if let Some(origin) = origin {
        request.headers_mut().insert("origin", origin.parse().unwrap());
    }
    let (ws, _) = tokio_tungstenite::connect_async(request).await?;
    Ok(Client { ws, next: 0, frames: vec![] })
}

#[tokio::test]
async fn the_socket_serves_snapshots_commands_and_ordered_events() {
    let h = harness().await;
    let server = start(&h).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let mut client = connect(&server, None).await.unwrap();
    let snapshot = client.call("shell.snapshot", json!({})).await;
    assert_eq!(snapshot["workspaces"].as_array().unwrap().len(), 1);
    client.call("events.subscribe", json!({ "afterSequence": snapshot["sequence"] })).await;
    let result = client
        .call("dispatch", json!({ "command": { "type": "view.create", "commandId": "c1", "viewId": "v1", "runId": "r1", "workspaceId": ws, "need": "Notes" } }))
        .await;
    assert_eq!(result["ok"], true);
    h.drain().await;
    client.collect(Duration::from_millis(300)).await;
    let types = client.event_types();
    assert!(types.contains(&"view.upserted".to_string()) && types.contains(&"view.version.added".to_string()), "{types:?}");
    let sequences: Vec<u64> = client.frames.iter().filter(|f| f["kind"] == "event").map(|f| f["envelope"]["sequence"].as_u64().unwrap()).collect();
    assert!(sequences.windows(2).all(|w| w[1] == w[0] + 1), "{sequences:?}");
    let view = client.call("view.snapshot", json!({ "viewId": "v1" })).await;
    assert!(view["currentHtml"].as_str().unwrap().contains("Notes"));
    let stored = client.call("store.set", json!({ "viewId": "v1", "key": "k", "value": { "a": 1 } })).await;
    assert_eq!(stored["value"], json!({ "a": 1 }));
    // Emptying the page's data tells an open canvas which keys changed.
    client.call("store.set", json!({ "viewId": "v1", "key": "k2", "value": 2 })).await;
    let cleared = client.call("store.clear", json!({ "viewId": "v1" })).await;
    assert!(cleared["cleared"].as_u64().unwrap() >= 2, "{cleared}");
    assert_eq!(client.call("store.list", json!({ "viewId": "v1" })).await, json!([]));
    assert!(h.view("v1").current_version > 0, "the page itself stays");
    server.shutdown.cancel();
    h.close().await;
}

#[tokio::test]
async fn sockets_need_the_session_secret_and_an_allowed_origin() {
    let h = harness().await;
    let server = start(&h).await;
    assert!(connect(&server, Some("https://evil.example")).await.is_err());
    assert!(connect(&server, Some(&server.url)).await.is_ok());
    // Without the session secret, even a client with no Origin is refused.
    assert!(connect_with(&server.url, "", None).await.is_err());
    assert!(connect_with(&server.url, "wrong-token-wrong-token", None).await.is_err());
    server.shutdown.cancel();
    h.close().await;
}

#[tokio::test]
async fn mcp_exposes_a_turns_tools_only_with_its_token() {
    let h = harness().await;
    let server = start(&h).await;
    let toolkit = Arc::new(ViewToolkit::new(h.app.orch.clone(), "no-such-run".into(), beseem_server::tools::ToolkitKind::Builder));
    let token = h.app.gateway.issue(toolkit);
    let http = reqwest::Client::new();
    let post = |body: Value, token: &str| {
        http.post(format!("{}/mcp", server.url)).bearer_auth(token).header("accept", "application/json, text/event-stream").json(&body).send()
    };
    let init: Value = post(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } } }), &token)
        .await.unwrap().json().await.unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "beseem");
    let accepted = post(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), &token).await.unwrap();
    assert_eq!(accepted.status(), 202);
    let list: Value = post(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }), &token).await.unwrap().json().await.unwrap();
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"view_write") && names.contains(&"store_set"));
    let call: Value = post(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "view_read", "arguments": {} } }), &token)
        .await.unwrap().json().await.unwrap();
    assert_eq!(call["result"]["isError"], true); // the run does not exist: tools refuse

    h.app.gateway.revoke(&token);
    let denied = post(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }), &token).await.unwrap();
    assert_eq!(denied.status(), 401);
    server.shutdown.cancel();
    h.close().await;
}

/// A website connector with a reading action and an event, paused so nothing opens a browser.
fn site_connector(h: &Harness, ws: &str, name: &str) -> beseem_core::Connector {
    use beseem_server::connectors::service::SaveRequest;
    let script = format!(
        "connector({{ name: '{name}', start: 'https://portail.exemple.fr/', hosts: ['portail.exemple.fr'], \
         actions: {{ invoices: {{ kind: 'read', label: 'Factures', description: 'x', run() {{ return []; }} }} }}, \
         events: {{ new_invoice: {{ label: 'Nouvelle facture', action: 'invoices', key: 'number', everyMinutes: 30 }} }} }})"
    );
    let saved = h.app.connectors.save(SaveRequest { connector_id: None, view_id: None, workspace_id: ws.into(), login_id: None, script, author: "user".into() }).unwrap();
    h.app.connectors.set_paused(&saved.id, true).unwrap()
}

#[tokio::test]
async fn a_view_reaches_only_the_connections_it_may_use() {
    let h = harness().await;
    let server = start(&h).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    let (other_ws, _) = h.setup_workspace("Perso").await;
    assert!(h.create_view(&ws, "v1", "r1", "Factures").ok);
    h.drain().await;
    let (a, b) = (site_connector(&h, &ws, "Portail A"), site_connector(&h, &ws, "Portail B"));
    let elsewhere = site_connector(&h, &other_ws, "Ailleurs");
    let source = |id: &str, connector: &str| beseem_core::SourceDefinition {
        id: id.into(),
        label: id.into(),
        connector_id: connector.into(),
        action_id: "invoices".into(),
        input: json!({}),
        shape: beseem_core::SourceShape::List,
        fields: vec![],
        key: None,
        every_minutes: 60,
    };
    h.app.sources.define(&ws, source("from_a", &a.id)).unwrap();
    h.app.sources.define(&ws, source("from_b", &b.id)).unwrap();
    let mut client = connect(&server, None).await.unwrap();
    let call = |connector: &str| json!({ "viewId": "v1", "connectorId": connector, "actionId": "invoices", "input": {} });

    // By default a view may use every connection of its workspace (here: both refused as paused).
    assert_eq!(h.view("v1").connector_access, beseem_core::ConnectorAccess::All);
    let reply = client.call_raw("connectors.call", call(&a.id)).await;
    assert_eq!((reply["ok"].as_bool(), reply["result"]["error"]["key"].as_str()), (Some(true), Some("connector.paused")), "{reply}");

    // Only B: connections of another workspace, or unknown ones, are refused.
    let only = |ids: Vec<&str>| h.dispatch(json!({ "type": "view.connections.set", "viewId": "v1", "access": { "mode": "only", "connectorIds": ids } }));
    assert_eq!(only(vec![&elsewhere.id]).code.as_deref(), Some("connector_not_found"));
    assert_eq!(only(vec!["connector_nope"]).code.as_deref(), Some("connector_not_found"));
    assert!(only(vec![&b.id, &b.id]).ok);
    assert_eq!(h.view("v1").connector_access, beseem_core::ConnectorAccess::Only { connector_ids: vec![b.id.clone()] }, "duplicates dropped");

    // The canvas: calls, live events and sources of A are refused, B's still work.
    let refused = client.call_raw("connectors.call", call(&a.id)).await;
    assert_eq!(refused["ok"], false);
    assert!(refused["error"]["message"].as_str().unwrap().contains("may not use"), "{refused}");
    assert_eq!(client.call_raw("connectors.call", call(&b.id)).await["result"]["error"]["key"], "connector.paused");
    let watch = |connector: &str| json!({ "viewId": "v1", "connectorId": connector, "event": "new_invoice" });
    assert_eq!(client.call_raw("connectors.watch", watch(&a.id)).await["error"]["code"], "not_allowed");
    assert_eq!(client.call_raw("connectors.watch", watch(&b.id)).await["ok"], true);
    assert_eq!(client.call_raw("sources.get", json!({ "viewId": "v1", "sourceId": "from_a" })).await["ok"], false);
    assert_eq!(client.call_raw("sources.get", json!({ "viewId": "v1", "sourceId": "from_b" })).await["ok"], true);

    // Back to every connection.
    assert!(h.dispatch(json!({ "type": "view.connections.set", "viewId": "v1", "access": { "mode": "all" } })).ok);
    assert_eq!(client.call_raw("connectors.watch", watch(&a.id)).await["ok"], true);
    server.shutdown.cancel();
    h.close().await;
}

#[tokio::test]
async fn a_canvas_sees_the_task_runs_of_its_view() {
    use beseem_core::{DomainEvent, ModelSelection, Run, RunKind, RunStatus};
    let h = harness().await;
    let server = start(&h).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    assert!(h.create_view(&ws, "v1", "r1", "Mails").ok);
    assert!(h.create_view(&ws, "v2", "r2", "Notes").ok);
    h.drain().await;
    let ago = |minutes: i64| (chrono::Utc::now() - chrono::Duration::minutes(minutes)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let run = |id: &str, view: &str, status: RunStatus, input: Value, ended_minutes_ago: Option<i64>| Run {
        id: id.into(),
        view_id: view.into(),
        workspace_id: ws.clone(),
        kind: RunKind::Task,
        parent_run_id: None,
        status,
        prompt: String::new(),
        model_selection: ModelSelection { account_id: "a".into(), model: String::new() },
        error: None,
        task_id: Some(if id.contains("event") { "nouveaux" } else { "rattraper" }.into()),
        task_input: Some(input),
        created_at: ago(ended_minutes_ago.unwrap_or(0) + 1),
        started_at: (status != RunStatus::Queued).then(|| ago(ended_minutes_ago.unwrap_or(0) + 1)),
        completed_at: ended_minutes_ago.map(ago),
    };
    let events = |n: usize| json!({ "events": (0..n).map(|i| json!({ "kind": "mail.new", "connectorId": "c", "data": { "id": i } })).collect::<Vec<_>>() });
    let runs = vec![
        run("run-event-a", "v1", RunStatus::Running, events(20), None),
        run("run-event-b", "v1", RunStatus::Queued, events(10), None),
        run("run-catchup", "v1", RunStatus::Completed, json!({}), Some(2)),
        run("run-failed", "v1", RunStatus::Failed, json!({}), Some(5)),
        run("run-old", "v1", RunStatus::Completed, json!({}), Some(60)),
        run("run-other-view", "v2", RunStatus::Running, events(3), None),
    ];
    h.app
        .orch
        .commit(|_| Ok(Some(beseem_server::orchestrator::Commit::events(runs.into_iter().map(|run| DomainEvent::RunUpserted { run }).collect()))))
        .unwrap();
    let mut client = connect(&server, None).await.unwrap();
    let active = client.call("tasks.active", json!({ "viewId": "v1" })).await;
    let seen: Vec<(&str, &str, Value)> =
        active.as_array().unwrap().iter().map(|r| (r["runId"].as_str().unwrap(), r["status"].as_str().unwrap(), r["items"].clone())).collect();
    let mut ids: Vec<&str> = seen.iter().map(|r| r.0).collect();
    ids.sort();
    assert_eq!(ids, vec!["run-catchup", "run-event-a", "run-event-b", "run-failed"], "{active}");
    assert!(seen.contains(&("run-event-a", "running", json!(20))));
    assert!(seen.contains(&("run-event-b", "queued", json!(10))));
    assert!(seen.contains(&("run-catchup", "completed", Value::Null)), "no events input: no count");
    let catchup = active.as_array().unwrap().iter().find(|r| r["runId"] == "run-catchup").unwrap();
    assert_eq!(catchup["taskId"], "rattraper");
    assert!(catchup["finishedAt"].is_string() && catchup["startedAt"].is_string() && catchup["createdAt"].is_string());
    // A longer window reaches the older run; an unknown view is refused.
    let wide = client.call("tasks.active", json!({ "viewId": "v1", "withinMinutes": 120 })).await;
    assert_eq!(wide.as_array().unwrap().len(), 5);
    assert_eq!(client.call_raw("tasks.active", json!({ "viewId": "nope" })).await["error"]["code"], "not_found");
    let other = client.call("tasks.active", json!({ "viewId": "v2" })).await;
    assert_eq!(other.as_array().unwrap().iter().map(|r| r["runId"].as_str().unwrap()).collect::<Vec<_>>(), vec!["run-other-view"]);
    server.shutdown.cancel();
    h.close().await;
}

#[tokio::test]
async fn a_deleted_view_stops_everything_and_leaves_the_lists() {
    use beseem_core::RunStatus;
    use chrono::TimeZone;
    let h = harness().await;
    let server = start(&h).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    assert!(h.create_view(&ws, "v1", "r1", "Notes").ok);
    assert!(h.create_view(&ws, "v2", "r2", "Autre").ok);
    h.drain().await;
    let save = |id: &str, instructions: &str, trigger: Value| {
        let result = h.dispatch(json!({
            "type": "view.task.save", "viewId": "v1", "author": "user",
            "task": { "id": id, "label": "Tâche", "instructions": instructions, "input": {}, "outputKey": id,
                      "trigger": trigger, "model": { "mode": "fast" } }
        }));
        assert!(result.ok, "{result:?}");
    };
    save("hourly", "Refresh.", json!({ "kind": "interval", "minutes": 60 }));
    save("slow", "Take your time [slow]", json!({ "kind": "manual" }));
    let mut client = connect(&server, None).await.unwrap();
    client.call("store.set", json!({ "viewId": "v1", "key": "k", "value": 1 })).await;
    assert!(h.dispatch(json!({ "type": "view.task.run", "viewId": "v1", "taskId": "slow", "runId": "t1" })).ok);
    h.wait_run("t1", RunStatus::Running).await;

    assert!(h.dispatch(json!({ "type": "view.archive", "viewId": "v1" })).ok);
    // Its running task is stopped, its data is gone.
    h.wait_run("t1", RunStatus::Interrupted).await;
    assert!(h.app.orch.read(|s| s.store_entries("v1")).is_empty());
    // Its scheduled tasks no longer start, and nothing more can run in it.
    let ten = chrono::Local.with_ymd_and_hms(2026, 11, 25, 10, 0, 0).unwrap();
    assert_eq!(h.app.schedule_tasks(ten), 0);
    let refused = h.dispatch(json!({ "type": "view.task.run", "viewId": "v1", "taskId": "slow", "runId": "t2" }));
    assert_eq!(refused.code.as_deref(), Some("view_archived"));
    // It leaves the lists; the other view stays.
    let snapshot = client.call("shell.snapshot", json!({})).await;
    let ids: Vec<&str> = snapshot["views"].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["v2"]);
    server.shutdown.cancel();
    h.close().await;
}

#[tokio::test]
async fn a_running_task_reports_what_it_is_doing_from_its_tool_calls() {
    use beseem_core::RunStatus;
    use beseem_server::tools::ToolkitKind;
    let h = harness().await;
    let server = start(&h).await;
    let (ws, _) = h.setup_workspace("Travail").await;
    assert!(h.create_view(&ws, "v1", "r1", "Messages").ok);
    h.drain().await;
    let task = json!({ "id": "rattraper", "label": "Rattraper", "instructions": "Catch up [slow]", "input": {}, "outputKey": "inbox",
                       "trigger": { "kind": "manual" }, "model": { "mode": "fast" } });
    assert!(h.dispatch(json!({ "type": "view.task.save", "viewId": "v1", "author": "user", "task": task })).ok);
    let script = "connector({ name: 'Boîte pro', start: 'https://mail.exemple.fr/', hosts: ['mail.exemple.fr'], \
                  actions: { mail_search: { kind: 'read', label: 'Chercher', description: 'x', run() { return []; } }, \
                             mail_read: { kind: 'read', label: 'Lire', description: 'y', run() { return {}; } } } })";
    let saved = h
        .app
        .connectors
        .save(beseem_server::connectors::service::SaveRequest { connector_id: Some("box".into()), view_id: None, workspace_id: ws.clone(), login_id: None, script: script.into(), author: "user".into() })
        .unwrap();
    h.app.connectors.set_paused(&saved.id, true).unwrap();
    let mut client = connect(&server, None).await.unwrap();
    assert!(h.dispatch(json!({ "type": "view.task.run", "viewId": "v1", "taskId": "rattraper", "runId": "t1" })).ok);
    h.wait_run("t1", RunStatus::Running).await;
    // No tool call yet: no activity.
    let active = client.call("tasks.active", json!({ "viewId": "v1" })).await;
    assert_eq!(active[0]["activity"], Value::Null, "{active}");

    let tools = ViewToolkit::new(h.app.orch.clone(), "t1".into(), ToolkitKind::Task)
        .with_connectors(h.app.connectors.clone())
        .with_ingest_wait(Duration::from_millis(300));
    assert!(!tools.call("store_list", json!({ "prefix": "inbox/" })).await.is_error);
    for input in [json!({ "query": "in:inbox" }), json!({ "query": "from:claire" })] {
        tools.call("connector_run", json!({ "id": "box", "action": "mail_search", "input": input })).await;
    }
    tools.call("connector_run", json!({ "id": "box", "action": "mail_read", "input": { "id": "m1" } })).await;
    for key in ["inbox/msg/a", "inbox/msg/b", "inbox/group/x"] {
        let out = tools.call("store_set", json!({ "key": key, "value": { "k": key } })).await;
        assert!(!out.is_error, "{}", out.text);
    }
    let refused = tools.call("store_set", json!({ "key": "elsewhere", "value": 1 })).await;
    assert!(refused.is_error, "outside the output key: {}", refused.text);
    assert!(!tools.call("memory_ingest", json!({ "content": "Relance fournisseur" })).await.is_error);

    let active = client.call("tasks.active", json!({ "viewId": "v1" })).await;
    let activity = &active[0]["activity"];
    assert_eq!(activity["calls"], 9, "{activity}");
    assert_eq!(activity["storeWrites"], 3, "a refused write does not count: {activity}");
    assert_eq!((activity["ingestsPending"].clone(), activity["ingestsDone"].clone()), (json!(0), json!(1)), "{activity}");
    let current = &activity["current"];
    assert_eq!((current["tool"].as_str(), current["running"].as_bool()), (Some("memory_ingest"), Some(false)), "{activity}");
    assert!(activity["since"].is_string());
    // The connector calls: searches and reads, by action.
    let ran = tools.call("connector_run", json!({ "id": "box", "action": "mail_search", "input": {} })).await;
    let active = client.call("tasks.active", json!({ "viewId": "v1" })).await;
    let activity = &active[0]["activity"];
    assert_eq!(activity["current"]["action"], "mail_search", "{activity}");
    assert_eq!(activity["current"]["connector"], "Boîte pro", "{activity}");
    // (A paused connection answers that it is paused: the call still went through.)
    assert!(!ran.is_error, "{}", ran.text);
    assert_eq!((activity["searches"].clone(), activity["reads"].clone()), (json!(3), json!(1)), "{activity}");

    // Open canvases get the activity pushed, throttled.
    client.collect(Duration::from_millis(1300)).await;
    let pushed: Vec<&Value> = client.frames.iter().filter(|f| f["kind"] == "activity").collect();
    assert!(!pushed.is_empty() && pushed.len() <= 4, "{pushed:?}");
    let last = pushed.last().unwrap();
    assert_eq!((last["update"]["viewId"].as_str(), last["update"]["runId"].as_str()), (Some("v1"), Some("t1")));
    assert_eq!(last["update"]["activity"]["calls"], 10, "the last push carries the latest state: {last}");

    // Once the run ended, it is forgotten.
    assert!(h.dispatch(json!({ "type": "run.interrupt", "runId": "t1" })).ok);
    h.wait_run("t1", RunStatus::Interrupted).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let active = client.call("tasks.active", json!({ "viewId": "v1" })).await;
    assert_eq!(active[0]["activity"], Value::Null, "{active}");
    assert!(h.app.orch.activity().get("t1").is_none());
    server.shutdown.cancel();
    h.close().await;
}
