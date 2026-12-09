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
