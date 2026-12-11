//! HTTP + WebSocket server: the web app, Beseem's MCP endpoint and a JSON-RPC socket.
//! Bound to localhost; sockets from other origins are refused.

use crate::app::App;
use crate::util::{constant_time_eq, now_iso, random_token};
use anyhow::{anyhow, bail, Result};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use beseem_core::decide::{ReadModel, Write};
use beseem_core::rpc::{CallReply, ServerPush, ShellSnapshot, ViewSnapshot};
use beseem_core::{DomainEvent, EventEnvelope, ProviderKind, StoreEntry};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct ServeOptions {
    pub host: String,
    pub port: u16,
    /// Built web app to serve.
    pub web_dir: Option<PathBuf>,
    /// Extra origins allowed to open the socket (the Vite dev server).
    pub allowed_origins: Vec<String>,
    /// Session secret required to open the socket; random when None.
    pub token: Option<String>,
}

pub struct RunningServer {
    pub url: String,
    /// Session secret: only whoever launched Beseem knows it (other users of the PC
    /// can reach localhost too).
    pub token: String,
    pub shutdown: CancellationToken,
    pub handle: tokio::task::JoinHandle<()>,
}

impl RunningServer {
    /// Address to open in a browser or webview: carries the session secret.
    pub fn app_url(&self) -> String {
        format!("{}/?token={}", self.url, self.token)
    }
}

#[derive(Clone)]
struct Ctx {
    app: Arc<App>,
    web_dir: Option<PathBuf>,
    origins: Arc<Vec<String>>,
    token: Arc<String>,
}

pub async fn serve(app: Arc<App>, options: ServeOptions) -> Result<RunningServer> {
    let listener = tokio::net::TcpListener::bind((options.host.as_str(), options.port)).await?;
    let addr: SocketAddr = listener.local_addr()?;
    let url = format!("http://{}:{}", options.host, addr.port());
    app.set_base_url(url.clone());
    let mut origins = vec![url.clone(), format!("http://localhost:{}", addr.port()), format!("http://127.0.0.1:{}", addr.port())];
    origins.extend(options.allowed_origins);
    let token = options.token.unwrap_or_else(random_token);
    let ctx = Ctx { app, web_dir: options.web_dir, origins: Arc::new(origins), token: Arc::new(token.clone()) };
    let router = Router::new()
        .route("/ws", get(ws_upgrade))
        .route("/mcp", post(mcp).get(|| async { StatusCode::METHOD_NOT_ALLOWED }))
        .route("/health", get(|| async { axum::Json(json!({ "ok": true })) }))
        .route("/oauth/google", get(google_callback))
        .route("/oauth/microsoft", get(microsoft_callback))
        .fallback(static_files)
        .with_state(ctx);
    let shutdown = CancellationToken::new();
    let signal = shutdown.clone();
    let handle = tokio::spawn(async move {
        let result = axum::serve(listener, router).with_graceful_shutdown(async move { signal.cancelled().await }).await;
        if let Err(error) = result {
            tracing::error!(%error, "server stopped");
        }
    });
    Ok(RunningServer { url, token, shutdown, handle })
}

/// Where Google's consent page sends the user back. The `state` (random, single use,
/// 15 minutes) is what ties the answer to a sign-in Beseem started.
async fn google_callback(State(ctx): State<Ctx>, headers: HeaderMap, Query(query): Query<HashMap<String, String>>) -> Response {
    let outcome = match (query.get("state"), query.get("code"), query.get("error")) {
        (Some(state), Some(code), None) => ctx.app.connectors.google_callback(state, code).await.map(|c| c.service.map(|s| s.account).unwrap_or_default()),
        (_, _, Some(error)) if error == "access_denied" => Err(anyhow!("denied")),
        _ => Err(anyhow!("invalid")),
    };
    signed_in_page("Google", &headers, outcome)
}

/// Where Microsoft's sign-in page sends the user back (an Outlook mailbox).
async fn microsoft_callback(State(ctx): State<Ctx>, headers: HeaderMap, Query(query): Query<HashMap<String, String>>) -> Response {
    let outcome = match (query.get("state"), query.get("code"), query.get("error")) {
        (Some(state), Some(code), None) => ctx.app.connectors.microsoft_callback(state, code).await.map(|c| c.service.map(|s| s.account).unwrap_or_default()),
        (_, _, Some(error)) if error == "access_denied" => Err(anyhow!("denied")),
        _ => Err(anyhow!("invalid")),
    };
    signed_in_page("Outlook", &headers, outcome)
}

/// The page the browser shows once a sign-in came back to Beseem.
fn signed_in_page(service: &str, headers: &HeaderMap, outcome: anyhow::Result<String>) -> Response {
    let french = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).is_some_and(|l| l.trim_start().starts_with("fr"));
    let (title, text) = match (&outcome, french) {
        (Ok(account), true) => (format!("{service} est connecté"), format!("Beseem peut maintenant utiliser {account}. Vous pouvez fermer cet onglet et revenir dans Beseem.")),
        (Ok(account), false) => (format!("{service} is connected"), format!("Beseem can now use {account}. You can close this tab and go back to Beseem.")),
        (Err(e), true) if e.to_string() == "denied" => ("Connexion annulée".into(), "Rien n'a été connecté. Vous pouvez fermer cet onglet.".into()),
        (Err(e), false) if e.to_string() == "denied" => ("Connection cancelled".into(), "Nothing was connected. You can close this tab.".into()),
        (Err(e), true) if e.to_string() == "mail_refused" => ("La boîte a refusé la connexion".into(), "Pour un compte professionnel, l'administrateur doit autoriser IMAP et SMTP pour cette boîte. Recommencez ensuite depuis Beseem.".into()),
        (Err(e), false) if e.to_string() == "mail_refused" => ("The mailbox refused the connection".into(), "For a work account, the administrator must allow IMAP and SMTP for this mailbox. Then start again from Beseem.".into()),
        (Err(e), true) if e.to_string() == "no_product" => ("Aucun accès donné".into(), "Cochez au moins un service sur la page de Google, puis recommencez depuis Beseem.".into()),
        (Err(e), false) if e.to_string() == "no_product" => ("No access given".into(), "Tick at least one service on Google's page, then start again from Beseem.".into()),
        (Err(_), true) => ("La connexion n'a pas abouti".into(), "Recommencez depuis la page Connexions de Beseem.".into()),
        (Err(_), false) => ("The connection did not go through".into(), "Start again from Beseem's Connections page.".into()),
    };
    if let Err(error) = &outcome {
        tracing::warn!("{service} sign-in: {error:#}");
    }
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let page = format!(
        r#"<!doctype html><html lang="{lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Beseem</title>
<style>:root{{color-scheme:light dark;--bg:#f6f1e8;--card:#fffdf8;--text:#2b2620;--muted:#6f665b;--accent:#c4643c}}
@media (prefers-color-scheme:dark){{:root{{--bg:#1d1a17;--card:#272320;--text:#f1ebe2;--muted:#b3a99c;--accent:#e08a5f}}}}
body{{margin:0;min-height:100vh;display:grid;place-items:center;background:var(--bg);color:var(--text);font:16px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif}}
main{{background:var(--card);border-radius:18px;padding:32px 36px;max-width:440px;margin:16px;box-shadow:0 1px 2px rgba(0,0,0,.06),0 8px 30px rgba(0,0,0,.06)}}
h1{{font:600 24px/1.2 Georgia,serif;margin:0 0 8px}}p{{margin:0;color:var(--muted)}}b{{color:var(--accent)}}</style></head>
<body><main><h1>{title}</h1><p>{text}</p></main></body></html>"#,
        lang = if french { "fr" } else { "en" },
        title = escape(&title),
        text = escape(&text),
    );
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], page).into_response()
}

async fn mcp(State(ctx): State<Ctx>, headers: HeaderMap, body: Bytes) -> Response {
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON").into_response();
    };
    ctx.app.gateway.handle(headers, value).await
}

async fn static_files(State(ctx): State<Ctx>, uri: Uri) -> Response {
    let Some(root) = ctx.web_dir.filter(|d| d.is_dir()) else {
        return ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], "Beseem server is running. Start the web app with `pnpm dev`.")
            .into_response();
    };
    let requested = uri.path().trim_start_matches('/');
    // Only plain path segments: no "..", no absolute or drive paths.
    let safe = requested.split('/').all(|s| !s.is_empty() && s != ".." && s != "." && !s.contains(['\\', ':']));
    let mut file = if safe && !requested.is_empty() { root.join(requested) } else { root.join("index.html") };
    if !file.is_file() {
        file = root.join("index.html"); // SPA fallback
    }
    match tokio::fs::read(&file).await {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&file).first_or_octet_stream();
            ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string())], bytes).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn ws_upgrade(
    State(ctx): State<Ctx>,
    Query(query): Query<HashMap<String, String>>,
    ws: WebSocketUpgrade,
    request: Request,
) -> Response {
    // The session secret is required; browsers must also come from an allowed origin.
    let presented = query.get("token").map(String::as_str).unwrap_or_default();
    if !constant_time_eq(presented, &ctx.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(origin) = request.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        if !ctx.origins.iter().any(|o| o == origin) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    ws.max_message_size(8 * 1024 * 1024).on_upgrade(move |socket| connection(ctx, socket))
}

/// Per-connection state: the last sequence sent, guarded so that replays and live
/// events are never sent out of order or twice.
struct Conn {
    /// Bounded: a stalled client (suspended tab) cannot grow memory without limit.
    out: mpsc::Sender<Message>,
    cursor: Mutex<Option<u64>>,
    /// Events were dropped because the queue was full: catch up from the database.
    behind: AtomicBool,
}

const OUTGOING_CAPACITY: usize = 2048;

fn push_message(push: &ServerPush) -> Message {
    let mut value = serde_json::to_value(push).expect("pushes serialize");
    value["type"] = json!("push");
    Message::Text(value.to_string().into())
}

impl Conn {
    /// Responses wait for room in the queue.
    async fn reply(&self, value: Value) {
        let _ = self.out.send(Message::Text(value.to_string().into())).await;
    }

    /// Best-effort pushes (logins, downloads).
    fn notify(&self, push: &ServerPush) {
        let _ = self.out.try_send(push_message(push));
    }

    /// Sends one event if there is room; false when the queue is full.
    fn try_event(&self, envelope: EventEnvelope) -> bool {
        self.out.try_send(push_message(&ServerPush::Event { envelope: Box::new(envelope) })).is_ok()
    }

    /// Sends live events after the cursor; when behind, catches up from the database.
    async fn forward(&self, app: &App, envelope: Option<EventEnvelope>) {
        {
            let mut cursor = self.cursor.lock().await;
            let Some(current) = *cursor else { return };
            match envelope {
                Some(envelope) if !self.behind.load(Ordering::Relaxed) && envelope.sequence == current + 1 => {
                    let sequence = envelope.sequence;
                    if self.try_event(envelope) {
                        *cursor = Some(sequence);
                    } else {
                        self.behind.store(true, Ordering::Relaxed);
                    }
                    return;
                }
                Some(envelope) if envelope.sequence <= current => return,
                _ => {}
            }
        }
        self.catch_up(app).await;
    }

    async fn catch_up(&self, app: &App) {
        let mut cursor = self.cursor.lock().await;
        let Some(mut current) = *cursor else { return };
        self.behind.store(false, Ordering::Relaxed);
        loop {
            let batch = match app.orch.events_after(current, 1000) {
                Ok(batch) => batch,
                Err(error) => {
                    tracing::error!(%error, "replay failed");
                    break;
                }
            };
            if batch.is_empty() {
                break;
            }
            for envelope in batch {
                let sequence = envelope.sequence;
                if !self.try_event(envelope) {
                    // Still full: resume from here with the next event or tick.
                    self.behind.store(true, Ordering::Relaxed);
                    *cursor = Some(current);
                    return;
                }
                current = sequence;
            }
        }
        *cursor = Some(current);
    }
}

async fn connection(ctx: Ctx, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (out, mut outgoing) = mpsc::channel::<Message>(OUTGOING_CAPACITY);
    let conn = Arc::new(Conn { out, cursor: Mutex::new(None), behind: AtomicBool::new(false) });
    let writer = tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });

    let app = ctx.app.clone();
    let mut events = app.orch.subscribe();
    let mut logins = app.accounts.subscribe_logins();
    let mut runtimes = app.runtimes.subscribe();
    let mut activities = app.orch.activity().subscribe();
    let mut consolidations = app.orch.consolidation_activity().subscribe();
    let pushes = {
        let (conn, app) = (conn.clone(), app.clone());
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
            loop {
                tokio::select! {
                    event = events.recv() => match event {
                        Ok(envelope) => conn.forward(&app, Some(envelope)).await,
                        Err(broadcast::error::RecvError::Lagged(_)) => conn.forward(&app, None).await,
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    Ok(state) = logins.recv() => conn.notify(&ServerPush::Login { state }),
                    Ok(progress) = runtimes.recv() => conn.notify(&ServerPush::Runtime { progress }),
                    Ok(update) = activities.recv() => conn.notify(&ServerPush::Activity { update }),
                    Ok(activity) = consolidations.recv() => conn.notify(&ServerPush::ConsolidationActivity { activity }),
                    // A client that fell behind catches up once its queue drains.
                    _ = tick.tick() => if conn.behind.load(Ordering::Relaxed) { conn.catch_up(&app).await },
                }
            }
        })
    };

    while let Some(Ok(message)) = stream.next().await {
        let Message::Text(text) = message else { continue };
        let Ok(request) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(id) = request.get("id").and_then(Value::as_i64) else { continue };
        let method = request.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let (conn, app) = (conn.clone(), app.clone());
        // Requests run concurrently; responses carry their id.
        tokio::spawn(async move {
            let reply = match handle(&app, &conn, &method, params).await {
                Ok(result) => json!({ "type": "response", "id": id, "ok": true, "result": result }),
                Err(error) => {
                    let (code, message) = match error.downcast_ref::<RpcError>() {
                        Some(e) => (e.code.clone(), e.message.clone()),
                        None => {
                            tracing::error!(method, error = %format!("{error:#}"), "rpc failed");
                            ("internal".into(), format!("{error:#}"))
                        }
                    };
                    json!({ "type": "response", "id": id, "ok": false, "error": { "code": code, "message": message } })
                }
            };
            conn.reply(reply).await;
        });
    }
    pushes.abort();
    writer.abort();
}

#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
struct RpcError {
    code: String,
    message: String,
}

/// Errors of the login service are codes (`invalid_domain`…), translated by the app.
fn login_error(error: &anyhow::Error) -> anyhow::Error {
    let code = error.to_string();
    let known = ["invalid_domain", "not_found", "invalid_workspace", "no_workspace", "invalid_totp", "too_long", "password_required", "not_requested"];
    if known.contains(&code.as_str()) {
        rpc_error(&format!("login_{code}"), &code)
    } else {
        tracing::error!(error = %error, "login operation failed");
        rpc_error("login_failed", "The login could not be saved.")
    }
}

fn rpc_error(code: &str, message: &str) -> anyhow::Error {
    RpcError { code: code.into(), message: message.into() }.into()
}

fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 200)
        .ok_or_else(|| rpc_error("invalid_params", &format!("`{key}` is missing or invalid")))
}

/// Ids end up in file paths: letters, digits, `-` and `_` only.
fn id_param<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    let value = str_param(params, key)?;
    if !beseem_core::commands::is_valid_id(value) {
        bail!(rpc_error("invalid_params", &format!("`{key}` is invalid")));
    }
    Ok(value)
}

/// The optional `viewId` of a connection made from a view's request card.
fn view_param(params: &Value) -> Result<Option<String>> {
    match params.get("viewId") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => Ok(Some(id_param(params, "viewId")?.to_string())),
    }
}

/// How long `tasks.run` and `actions.call` wait for a task before answering "still running".
const TASK_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

async fn handle(app: &Arc<App>, conn: &Conn, method: &str, params: Value) -> Result<Value> {
    Ok(match method {
        "shell.snapshot" => {
            let sequence = app.orch.last_sequence();
            let snapshot = app.orch.read(|s| ShellSnapshot {
                sequence,
                workspaces: s.workspaces(),
                // Archived views are deleted for the user.
                views: s.views().into_iter().filter(|v| v.archived_at.is_none()).collect(),
                accounts: s.accounts(),
                logins: s.logins(),
                connectors: s.connectors(),
                pending_confirmations: s.pending_confirmations(),
                sources: s.sources(),
                active_runs: s.active_runs(),
            });
            serde_json::to_value(snapshot)?
        }
        "view.snapshot" => {
            let view_id = id_param(&params, "viewId")?;
            let sequence = app.orch.last_sequence();
            let snapshot = app.orch.read(|s| {
                let view = s.view(view_id)?;
                Some(ViewSnapshot {
                    sequence,
                    versions: s.versions(view_id),
                    current_html: if view.current_version > 0 { s.version(view_id, view.current_version).map(|v| v.html) } else { None },
                    items: s.items(view_id, 500),
                    runs: s.runs_for_view(view_id, 50),
                    task_runs: s.last_task_runs(view_id),
                    view,
                })
            });
            serde_json::to_value(snapshot.ok_or_else(|| rpc_error("not_found", "View not found."))?)?
        }
        "view.version" => {
            let view_id = id_param(&params, "viewId")?;
            let number = params.get("version").and_then(Value::as_u64).ok_or_else(|| rpc_error("invalid_params", "`version` is missing"))?;
            let version = app.orch.read(|s| s.version(view_id, number as u32));
            serde_json::to_value(version.ok_or_else(|| rpc_error("not_found", "Version not found."))?)?
        }
        "dispatch" => serde_json::to_value(app.orch.dispatch(params.get("command").cloned().unwrap_or(Value::Null)))?,
        "events.subscribe" => {
            let after = params.get("afterSequence").and_then(Value::as_u64).ok_or_else(|| rpc_error("invalid_params", "`afterSequence` is missing"))?;
            let first = app.orch.first_sequence();
            if first > 0 && after + 1 < first {
                bail!(rpc_error("resync_required", "Events were pruned; take a new snapshot."));
            }
            *conn.cursor.lock().await = Some(after);
            conn.catch_up(app).await;
            json!({ "sequence": conn.cursor.lock().await.unwrap_or(after) })
        }
        "accounts.detect" => serde_json::to_value(app.accounts.detect().await?)?,
        "accounts.add" => {
            let provider: ProviderKind = serde_json::from_value(params.get("provider").cloned().unwrap_or(Value::Null))
                .map_err(|_| rpc_error("invalid_params", "`provider` is invalid"))?;
            let label = params.get("label").and_then(Value::as_str).unwrap_or_default();
            serde_json::to_value(app.accounts.add(id_param(&params, "accountId")?, provider, label).await?)?
        }
        "accounts.refresh" => serde_json::to_value(app.accounts.refresh(id_param(&params, "accountId")?).await?)?,
        "accounts.remove" => json!({ "removed": app.accounts.remove(id_param(&params, "accountId")?)? }),
        "accounts.models" => serde_json::to_value(app.accounts.models(id_param(&params, "accountId")?).await?)?,
        "accounts.login.start" => serde_json::to_value(app.accounts.start_login(id_param(&params, "accountId")?).await?)?,
        "accounts.login.input" => {
            let text = params.get("text").and_then(Value::as_str).filter(|t| t.len() <= 2000).unwrap_or_default();
            serde_json::to_value(app.accounts.login_input(id_param(&params, "loginId")?, text).await?)?
        }
        "accounts.login.cancel" => serde_json::to_value(app.accounts.cancel_login(id_param(&params, "loginId")?)?)?,
        "store.list" => {
            let view_id = id_param(&params, "viewId")?;
            serde_json::to_value(app.orch.read(|s| s.store_entries(view_id)))?
        }
        "store.set" => {
            let view_id = id_param(&params, "viewId")?.to_string();
            let key = str_param(&params, "key")?.to_string();
            let value = params.get("value").cloned().unwrap_or(Value::Null);
            if value.to_string().len() > 1_000_000 {
                bail!(rpc_error("too_large", "Value too large."));
            }
            let at = now_iso();
            app.orch.commit(|store| {
                if store.view(&view_id).is_none() {
                    return Err(anyhow!(rpc_error("not_found", "View not found.")));
                }
                let write = if value.is_null() {
                    Write::DeleteStoreValue { view_id: view_id.clone(), key: key.clone() }
                } else {
                    Write::SetStoreValue { view_id: view_id.clone(), key: key.clone(), value: value.clone(), at: at.clone() }
                };
                Ok(Some(crate::orchestrator::Commit {
                    writes: vec![write],
                    events: vec![DomainEvent::ViewStoreChanged { view_id: view_id.clone(), key: key.clone() }],
                    ..Default::default()
                }))
            })?;
            serde_json::to_value(StoreEntry { key, value, updated_at: at })?
        }
        // Empties what a page saved; the page, its tasks and its versions stay.
        "store.clear" => {
            let view_id = id_param(&params, "viewId")?.to_string();
            let cleared = app.orch.write(|store| {
                if store.view(&view_id).is_none() {
                    return Err(anyhow!(rpc_error("not_found", "View not found.")));
                }
                let keys: Vec<String> = store.store_entries(&view_id).into_iter().map(|e| e.key).collect();
                if keys.is_empty() {
                    return Ok((None, 0));
                }
                // One change per key: an open canvas reloads what it shows.
                let events = keys.iter().map(|key| DomainEvent::ViewStoreChanged { view_id: view_id.clone(), key: key.clone() }).collect();
                let commit = crate::orchestrator::Commit { writes: vec![Write::ClearStore { view_id: view_id.clone() }], events, ..Default::default() };
                Ok((Some(commit), keys.len()))
            })?;
            json!({ "cleared": cleared })
        }
        "tasks.run" => {
            let view_id = id_param(&params, "viewId")?;
            let task_id = id_param(&params, "taskId")?;
            let input = params.get("input").cloned().unwrap_or(Value::Null);
            serde_json::to_value(crate::actions::run_task(&app.orch, view_id, task_id, input, TASK_WAIT).await?)?
        }
        // A view's canvas follows its task runs: those queued or running, and those that
        // ended in the last minutes.
        "tasks.active" => {
            let view_id = id_param(&params, "viewId")?;
            let minutes = params.get("withinMinutes").and_then(Value::as_u64).unwrap_or(10).min(24 * 60);
            let since = (chrono::Utc::now() - chrono::Duration::minutes(minutes as i64)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let runs = app.orch.read(|s| {
                s.view(view_id).map(|_| s.recent_task_runs(view_id, &since))
            });
            let runs = runs.ok_or_else(|| rpc_error("not_found", "View not found."))?;
            let activity = app.orch.activity();
            let infos: Vec<_> = runs
                .iter()
                .map(|run| beseem_core::rpc::TaskRunInfo {
                    activity: run.status.is_active().then(|| activity.get(&run.id)).flatten(),
                    ..beseem_core::rpc::TaskRunInfo::from(run)
                })
                .collect();
            serde_json::to_value(infos)?
        }
        "actions.call" => {
            let caller = id_param(&params, "callerViewId")?;
            let target = id_param(&params, "viewId")?;
            let action = id_param(&params, "actionId")?;
            let input = params.get("input").cloned().unwrap_or_else(|| json!({}));
            let outcome = app.orch.read(|s| crate::actions::resolve(s, caller, target, action, &input));
            let reply = match outcome {
                Err(error) => CallReply::refused(beseem_core::Message::raw(error.to_string())),
                Ok(crate::actions::ActionOutcome::Value(value)) => CallReply::value(value),
                Ok(crate::actions::ActionOutcome::RunTask { view_id, task_id, input }) => {
                    crate::actions::run_task(&app.orch, &view_id, &task_id, input, TASK_WAIT).await?
                }
            };
            serde_json::to_value(reply)?
        }
        "view.export" => {
            let view_id = id_param(&params, "viewId")?;
            let with_data = params.get("withData").and_then(Value::as_bool).unwrap_or(false);
            let export = app.orch.read(|s| crate::catalog::export_view(s, view_id, with_data));
            serde_json::to_value(export.ok_or_else(|| rpc_error("not_found", "View not found."))?)?
        }
        "catalog.list" => serde_json::to_value(crate::catalog::presets())?,
        "catalog.upgrade" => {
            let view_id = id_param(&params, "viewId")?;
            let preset_id = id_param(&params, "presetId")?;
            let version = match params.get("export") {
                Some(raw) => {
                    let export: beseem_core::ViewExport = serde_json::from_value(raw.clone()).map_err(|_| rpc_error("invalid_params", "Not a view file."))?;
                    crate::catalog::upgrade_view_from(&app.orch, view_id, preset_id, export)
                }
                None => crate::catalog::upgrade_view(&app.orch, view_id, preset_id),
            }
            .map_err(|e| rpc_error("refused", &e.to_string()))?;
            serde_json::json!({ "version": version })
        }
        "memory.snapshot" => {
            let workspace_id = id_param(&params, "workspaceId")?;
            crate::memory::live_snapshot(&app.orch, workspace_id)
        }
        "memory.consolidate" => {
            let workspace_id = id_param(&params, "workspaceId")?;
            let full = params.get("full").and_then(serde_json::Value::as_bool).unwrap_or(false);
            serde_json::to_value(app.memory.consolidate(workspace_id, full).map_err(|e| rpc_error("refused", &e.to_string()))?)?
        }
        "memory.history" => {
            let workspace_id = id_param(&params, "workspaceId")?;
            let node_id = id_param(&params, "nodeId")?;
            let entries = app.orch.read(|s| {
                let node = s.memory_node(node_id).filter(|n| n.workspace_id == workspace_id);
                node.map(|_| s.memory_history_entries(node_id)).unwrap_or_default()
            });
            serde_json::to_value(entries)?
        }
        // Secrets arrive here from Beseem's own forms and go straight to the vault: they
        // are never logged, never put in an event, and never sent back.
        // A view's canvas calls a connector of its workspace.
        "connectors.call" => {
            let view_id = id_param(&params, "viewId")?;
            let view = app.orch.read(|s| s.view(view_id)).ok_or_else(|| rpc_error("not_found", "View not found."))?;
            let outcome = app
                .connectors
                .call(crate::connectors::service::CallRequest {
                    connector_id: id_param(&params, "connectorId")?.into(),
                    workspace_id: view.workspace_id.clone(),
                    action_id: id_param(&params, "actionId")?.into(),
                    input: params.get("input").cloned().unwrap_or_else(|| json!({})),
                    caller: format!("view:{view_id}"),
                    idempotency_key: params.get("idempotencyKey").and_then(Value::as_str).map(|k| k.chars().take(200).collect()),
                    repair_in: Some(view_id.to_string()),
                })
                .await
                .map_err(|e| rpc_error("refused", &e.to_string()))?;
            let reply = match (outcome.status, outcome.code.as_deref()) {
                (beseem_core::ConnectorRunStatus::Completed, _) => CallReply::value(outcome.output.unwrap_or(Value::Null)),
                (_, code) => CallReply::refused(
                    beseem_core::Message::new(format!("connector.{}", code.unwrap_or("failed"))).with("detail", outcome.error.unwrap_or_default()),
                ),
            };
            serde_json::to_value(reply)?
        }
        "connectors.approve" => {
            let strings = |key: &str| -> Vec<String> {
                params.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
            };
            let connector = app
                .connectors
                .approve(id_param(&params, "connectorId")?, &strings("hosts"), &strings("writes"))
                .map_err(|e| rpc_error("refused", &e.to_string()))?;
            serde_json::to_value(connector)?
        }
        // A view's canvas reads a source of its workspace.
        "sources.get" => {
            let view_id = id_param(&params, "viewId")?;
            let view = app.orch.read(|s| s.view(view_id)).ok_or_else(|| rpc_error("not_found", "View not found."))?;
            let (source, data) = app.sources.read_for_view(&view, id_param(&params, "sourceId")?).map_err(|e| rpc_error("not_found", &e.to_string()))?;
            json!({ "data": data, "syncedAt": source.synced_at, "status": source.status, "error": source.last_error })
        }
        "sources.sync" => {
            let workspace_id = id_param(&params, "workspaceId")?;
            let source = app.sources.sync(workspace_id, id_param(&params, "sourceId")?).await.map_err(|e| rpc_error("refused", &e.to_string()))?;
            serde_json::to_value(source)?
        }
        "sources.remove" => {
            app.sources.remove(id_param(&params, "workspaceId")?, id_param(&params, "sourceId")?).map_err(|e| rpc_error("refused", &e.to_string()))?;
            json!({ "removed": true })
        }
        // An open canvas listens to a connector event (renewed every minute).
        "connectors.watch" => {
            let view_id = id_param(&params, "viewId")?;
            let view = app.orch.read(|s| s.view(view_id)).ok_or_else(|| rpc_error("not_found", "View not found."))?;
            let connector_id = id_param(&params, "connectorId")?;
            if !view.connector_access.allows(connector_id) {
                bail!(rpc_error("not_allowed", "This view may not use this connection."));
            }
            app.connectors
                .watch(&view.workspace_id, connector_id, str_param(&params, "event")?)
                .map_err(|e| rpc_error("refused", &e.to_string()))?;
            json!({ "ok": true })
        }
        "connectors.confirm" => {
            let accept = params.get("accept").and_then(Value::as_bool).unwrap_or(false);
            app.connectors.answer_confirmation(id_param(&params, "confirmationId")?, accept).map_err(|e| rpc_error("refused", &e.to_string()))?;
            json!({ "ok": true })
        }
        "connectors.confirmEach" => {
            let on = params.get("on").and_then(Value::as_bool).unwrap_or(false);
            let connector = app
                .connectors
                .set_confirm_each(id_param(&params, "connectorId")?, id_param(&params, "actionId")?, on)
                .map_err(|e| rpc_error("refused", &e.to_string()))?;
            serde_json::to_value(connector)?
        }
        "connectors.revoke" => {
            let connector = app
                .connectors
                .revoke(id_param(&params, "connectorId")?, id_param(&params, "actionId")?)
                .map_err(|e| rpc_error("refused", &e.to_string()))?;
            serde_json::to_value(connector)?
        }
        "connectors.pause" => {
            let paused = params.get("paused").and_then(Value::as_bool).unwrap_or(true);
            let connector = app.connectors.set_paused(id_param(&params, "connectorId")?, paused).map_err(|e| rpc_error("refused", &e.to_string()))?;
            serde_json::to_value(connector)?
        }
        "connectors.remove" => {
            app.connectors.remove(id_param(&params, "connectorId")?).await.map_err(|e| rpc_error("refused", &e.to_string()))?;
            json!({ "removed": true })
        }
        "google.status" => json!({ "configured": app.connectors.google.configured(), "products": app.connectors.google.products() }),
        "mail.clipboard" => {
            let input: crate::services::mail::MailInput =
                serde_json::from_value(params.get("mailbox").cloned().unwrap_or_default()).map_err(|_| rpc_error("invalid_params", "Invalid mailbox."))?;
            let connector_id = params.get("connectorId").and_then(Value::as_str).map(str::to_string);
            let start = params.get("start").and_then(Value::as_bool).unwrap_or(false);
            let connector = app.connectors.mail_connect_from_clipboard(id_param(&params, "workspaceId")?, &input, connector_id, view_param(&params)?, start).await.map_err(|e| {
                let code = e.to_string();
                if code.starts_with("mail_") {
                    rpc_error(&code, &code)
                } else {
                    rpc_error("refused", &code)
                }
            })?;
            json!({ "connector": connector })
        }
        "mail.connect" => {
            let input: crate::services::mail::MailInput =
                serde_json::from_value(params.get("mailbox").cloned().unwrap_or_default()).map_err(|_| rpc_error("invalid_params", "Invalid mailbox."))?;
            let connector_id = params.get("connectorId").and_then(Value::as_str).map(str::to_string);
            let connector = app.connectors.mail_connect_in_view(id_param(&params, "workspaceId")?, &input, connector_id, view_param(&params)?).await.map_err(|e| {
                let code = e.to_string();
                if code.starts_with("mail_") {
                    rpc_error(&code, &code)
                } else {
                    rpc_error("refused", &code)
                }
            })?;
            serde_json::to_value(connector)?
        }
        "microsoft.status" => json!({ "configured": app.connectors.mail.microsoft.configured() }),
        "microsoft.connect" => {
            // Microsoft takes any port on localhost for an installed app's answer.
            let base = reqwest::Url::parse(&app.base_url()).map_err(|e| rpc_error("refused", &e.to_string()))?;
            let redirect = format!("http://localhost:{}/oauth/microsoft", base.port_or_known_default().unwrap_or(80));
            let connector_id = params.get("connectorId").and_then(Value::as_str).map(str::to_string);
            let url = app
                .connectors
                .microsoft_authorize(id_param(&params, "workspaceId")?, connector_id, view_param(&params)?, &redirect)
                .map_err(|e| rpc_error("refused", &e.to_string()))?;
            json!({ "url": url })
        }
        "google.connect" => {
            // Google sends the user back to this local server once they have answered.
            let products: Vec<String> =
                params.get("products").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            let connector_id = params.get("connectorId").and_then(Value::as_str).map(str::to_string);
            let redirect = format!("{}/oauth/google", app.base_url());
            let url = app
                .connectors
                .google_authorize(id_param(&params, "workspaceId")?, &products, connector_id, view_param(&params)?, &redirect)
                .map_err(|e| rpc_error("refused", &e.to_string()))?;
            json!({ "url": url })
        }
        "connectors.repair" => {
            let view_id = params.get("viewId").and_then(Value::as_str);
            let connector = app.connectors.repair(id_param(&params, "connectorId")?, view_id).map_err(|e| rpc_error("refused", &e.to_string()))?;
            serde_json::to_value(connector)?
        }
        "connectors.journal" => serde_json::to_value(app.connectors.journal(id_param(&params, "connectorId")?, 50))?,
        "logins.save" => {
            let input: crate::logins::LoginInput =
                serde_json::from_value(params).map_err(|_| rpc_error("invalid_params", "Invalid login."))?;
            let login = app.logins.save(input).map_err(|e| login_error(&e))?;
            serde_json::to_value(login)?
        }
        "logins.decline" => {
            let login = app.logins.decline(id_param(&params, "loginId")?).map_err(|e| login_error(&e))?;
            serde_json::to_value(login)?
        }
        "logins.remove" => {
            app.logins.remove(id_param(&params, "loginId")?).map_err(|e| login_error(&e))?;
            json!({ "removed": true })
        }
        "memory.ingest" => {
            let workspace_id = id_param(&params, "workspaceId")?;
            let request: beseem_core::IngestRequest = serde_json::from_value(params.get("request").cloned().unwrap_or(Value::Null))
                .map_err(|_| rpc_error("invalid_params", "`request` is invalid"))?;
            let id = app.memory.queue_ingest(workspace_id, request).map_err(|e| rpc_error("refused", &e.to_string()))?;
            json!({ "ingestId": id })
        }
        "system.openExternal" => {
            // Sign-in pages and help links only: https, no credentials in the URL.
            let raw = params.get("url").and_then(Value::as_str).unwrap_or_default();
            let url = reqwest::Url::parse(raw).map_err(|_| rpc_error("invalid_params", "Invalid URL."))?;
            if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
                bail!(rpc_error("invalid_params", "Only https links can be opened."));
            }
            opener::open_browser(url.as_str()).map_err(|e| anyhow!("Could not open the browser: {e}"))?;
            json!({ "opened": true })
        }
        other => bail!(rpc_error("unknown_method", &format!("Unknown method {other}"))),
    })
}
