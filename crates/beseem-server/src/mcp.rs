//! Beseem's MCP endpoint for agents (streamable HTTP, stateless, JSON responses).
//! Each AI turn gets a bearer token bound to that turn's tools, revoked when it ends.
//! This is the seed of the per-workspace gateway: connections will plug in here.

use crate::tools::{definitions, ViewToolkit, MCP_SERVER_NAME};
use crate::util::{constant_time_eq, random_token};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const LATEST_PROTOCOL: &str = "2025-06-18";

#[derive(Default)]
pub struct McpGateway {
    grants: Mutex<HashMap<String, Arc<ViewToolkit>>>,
}

impl McpGateway {
    pub fn issue(&self, toolkit: Arc<ViewToolkit>) -> String {
        let token = random_token();
        self.grants.lock().unwrap_or_else(|p| p.into_inner()).insert(token.clone(), toolkit);
        token
    }

    pub fn revoke(&self, token: &str) {
        self.grants.lock().unwrap_or_else(|p| p.into_inner()).remove(token);
    }

    fn authorize(&self, headers: &HeaderMap) -> Option<Arc<ViewToolkit>> {
        let header = headers.get("authorization")?.to_str().ok()?;
        let presented = header.strip_prefix("Bearer ").or_else(|| header.strip_prefix("bearer "))?.trim();
        let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        grants.iter().find(|(token, _)| constant_time_eq(token, presented)).map(|(_, t)| t.clone())
    }

    /// POST /mcp
    pub async fn handle(&self, headers: HeaderMap, body: Value) -> Response {
        let Some(toolkit) = self.authorize(&headers) else {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "unauthorized" }))).into_response();
        };
        match body {
            Value::Array(batch) => {
                let mut out = Vec::new();
                for message in batch {
                    if let Some(reply) = handle_message(&toolkit, message).await {
                        out.push(reply);
                    }
                }
                if out.is_empty() {
                    StatusCode::ACCEPTED.into_response()
                } else {
                    Json(Value::Array(out)).into_response()
                }
            }
            message => match handle_message(&toolkit, message).await {
                Some(reply) => Json(reply).into_response(),
                None => StatusCode::ACCEPTED.into_response(),
            },
        }
    }
}

fn result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Handles one JSON-RPC message; notifications get no reply.
async fn handle_message(toolkit: &ViewToolkit, message: Value) -> Option<Value> {
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
    let Some(id) = message.get("id").cloned() else {
        return None; // notification (e.g. notifications/initialized)
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    Some(match method.as_str() {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(LATEST_PROTOCOL);
            result(
                id,
                json!({
                    "protocolVersion": requested,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": MCP_SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Tools to build and update the user's Beseem view.",
                }),
            )
        }
        "ping" => result(id, json!({})),
        "tools/list" => result(
            id,
            json!({
                "tools": definitions().into_iter().map(|t| json!({
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": t.input_schema,
                })).collect::<Vec<_>>()
            }),
        ),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let out = toolkit.call(name, args).await;
            result(id, json!({ "content": [{ "type": "text", "text": out.text }], "isError": out.is_error }))
        }
        "resources/list" => result(id, json!({ "resources": [] })),
        "prompts/list" => result(id, json!({ "prompts": [] })),
        _ => error(id, -32601, "Method not found"),
    })
}
