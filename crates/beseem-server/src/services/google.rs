//! The Google connector: sign-in with Google's own consent page (OAuth for installed
//! apps: loopback redirect to Beseem's local server, PKCE), the refresh token kept in the
//! vault, and each action a plain call to Gmail, Drive, Docs, Sheets or Calendar.
//! Neither the AI nor a canvas ever sees a token.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use beseem_core::services::*;
use reqwest::{Method, Url};
use serde_json::{json, Value};
use sha2::Digest;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Where Google's endpoints are (tests point them all to a local fake).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub auth: String,
    pub token: String,
    pub revoke: String,
    pub userinfo: String,
    pub gmail: String,
    pub drive: String,
    pub docs: String,
    pub sheets: String,
    pub calendar: String,
}

impl Endpoints {
    pub fn google() -> Self {
        Self {
            auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revoke: "https://oauth2.googleapis.com/revoke".into(),
            userinfo: "https://openidconnect.googleapis.com/v1/userinfo".into(),
            gmail: "https://gmail.googleapis.com/gmail/v1".into(),
            drive: "https://www.googleapis.com/drive/v3".into(),
            docs: "https://docs.googleapis.com/v1".into(),
            sheets: "https://sheets.googleapis.com/v4".into(),
            calendar: "https://www.googleapis.com/calendar/v3".into(),
        }
    }

    /// Everything under one base URL (a local fake of Google).
    pub fn under(base: &str) -> Self {
        let base = base.trim_end_matches('/');
        Self {
            auth: format!("{base}/auth"),
            token: format!("{base}/token"),
            revoke: format!("{base}/revoke"),
            userinfo: format!("{base}/userinfo"),
            gmail: format!("{base}/gmail/v1"),
            drive: format!("{base}/drive/v3"),
            docs: format!("{base}/docs/v1"),
            sheets: format!("{base}/sheets/v4"),
            calendar: format!("{base}/calendar/v3"),
        }
    }
}

/// Beseem's OAuth client for Google (an "installed app" client: its secret is not a
/// secret, Google's own guidance for desktop apps).
#[derive(Debug, Clone)]
pub struct GoogleConfig {
    pub client_id: String,
    pub client_secret: String,
    pub endpoints: Endpoints,
}

impl GoogleConfig {
    /// From BESEEM_GOOGLE_CLIENT_ID / BESEEM_GOOGLE_CLIENT_SECRET (at run time, or baked
    /// in at build time for released apps). BESEEM_GOOGLE_API replaces Google's hosts.
    pub fn from_env() -> Option<Self> {
        let read = |name: &str, built: Option<&'static str>| std::env::var(name).ok().or(built.map(str::to_string)).filter(|v| !v.trim().is_empty());
        let client_id = read("BESEEM_GOOGLE_CLIENT_ID", option_env!("BESEEM_GOOGLE_CLIENT_ID"))?;
        let client_secret = read("BESEEM_GOOGLE_CLIENT_SECRET", option_env!("BESEEM_GOOGLE_CLIENT_SECRET")).unwrap_or_default();
        let endpoints = std::env::var("BESEEM_GOOGLE_API").ok().map(|b| Endpoints::under(&b)).unwrap_or_else(Endpoints::google);
        Some(Self { client_id, client_secret, endpoints })
    }
}

/// Why a call failed.
#[derive(Debug)]
pub enum GoogleError {
    /// The token is refused for good: the user must sign in again.
    Reconnect(String),
    Failed(String),
}

impl std::fmt::Display for GoogleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GoogleError::Reconnect(m) | GoogleError::Failed(m) => f.write_str(m),
        }
    }
}

impl From<anyhow::Error> for GoogleError {
    fn from(error: anyhow::Error) -> Self {
        GoogleError::Failed(format!("{error:#}"))
    }
}

type GResult<T> = std::result::Result<T, GoogleError>;

/// A sign-in in progress (between the consent page and its answer).
#[derive(Debug, Clone)]
pub struct PendingSignIn {
    pub workspace_id: String,
    /// Signing in again for an existing connector.
    pub connector_id: Option<String>,
    verifier: String,
    redirect_uri: String,
    created: Instant,
}

/// What the consent page gave.
pub struct SignedIn {
    pub pending: PendingSignIn,
    pub account: String,
    pub scopes: Vec<String>,
    pub refresh_token: Zeroizing<String>,
    access_token: Zeroizing<String>,
    expires_in: u64,
}

const SIGN_IN_VALIDITY: Duration = Duration::from_secs(15 * 60);
const MAX_TEXT_CHARS: usize = 100_000;
const MAX_MAIL_CHARS: usize = 50_000;
const MAX_ROWS: usize = 2_000;

pub struct GoogleClient {
    config: Option<GoogleConfig>,
    http: reqwest::Client,
    pending: Mutex<HashMap<String, PendingSignIn>>,
    /// Access tokens by connector, with their end of validity.
    access: Mutex<HashMap<String, (Zeroizing<String>, Instant)>>,
}

fn random_text(bytes: usize) -> String {
    use rand::RngCore;
    let mut raw = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut raw);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok()
}

fn str_input<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn required<'a>(input: &'a Value, key: &str) -> GResult<&'a str> {
    str_input(input, key).ok_or_else(|| GoogleError::Failed(format!("missing `{key}` in the input")))
}

fn max_input(input: &Value, default: u64, max: u64) -> u64 {
    input.get("max").and_then(Value::as_u64).unwrap_or(default).clamp(1, max)
}

fn cut(mut text: String, max: usize) -> String {
    if text.chars().count() > max {
        text = text.chars().take(max).collect::<String>() + "\n… (cut)";
    }
    text
}

impl GoogleClient {
    pub fn new(config: Option<GoogleConfig>) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().unwrap_or_default();
        Self { config, http, pending: Mutex::new(HashMap::new()), access: Mutex::new(HashMap::new()) }
    }

    pub fn configured(&self) -> bool {
        self.config.is_some()
    }

    fn config(&self) -> Result<&GoogleConfig> {
        self.config.as_ref().ok_or_else(|| anyhow!("google_not_configured"))
    }

    fn endpoints(&self) -> GResult<&Endpoints> {
        Ok(&self.config().map_err(GoogleError::from)?.endpoints)
    }

    /// The consent page to open in the user's browser.
    pub fn authorize_url(&self, workspace_id: &str, products: &[String], connector_id: Option<String>, redirect_uri: &str) -> Result<String> {
        let config = self.config()?;
        let mut scopes = vec!["openid", "email"];
        for product in products {
            let wanted = google_scopes(product);
            if wanted.is_empty() {
                bail!("unknown_product");
            }
            scopes.extend(wanted);
        }
        if scopes.len() == 2 {
            bail!("no_product");
        }
        let verifier = random_text(48);
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
        let state = random_text(32);
        let mut url = Url::parse(&config.endpoints.auth)?;
        url.query_pairs_mut()
            .append_pair("client_id", &config.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", &scopes.join(" "))
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent");
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending.retain(|_, p| p.created.elapsed() < SIGN_IN_VALIDITY);
        pending.insert(
            state,
            PendingSignIn { workspace_id: workspace_id.into(), connector_id, verifier, redirect_uri: redirect_uri.into(), created: Instant::now() },
        );
        Ok(url.to_string())
    }

    /// The consent page's answer: exchanges the code for tokens (once per sign-in).
    pub async fn complete(&self, state: &str, code: &str) -> Result<SignedIn> {
        let config = self.config()?;
        let pending = self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(state);
        let pending = pending.filter(|p| p.created.elapsed() < SIGN_IN_VALIDITY).ok_or_else(|| anyhow!("unknown_sign_in"))?;
        let response = self
            .http
            .post(&config.endpoints.token)
            .form(&[
                ("code", code),
                ("client_id", config.client_id.as_str()),
                ("client_secret", config.client_secret.as_str()),
                ("redirect_uri", pending.redirect_uri.as_str()),
                ("grant_type", "authorization_code"),
                ("code_verifier", pending.verifier.as_str()),
            ])
            .send()
            .await
            .context("reaching Google")?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            bail!("Google refused the sign-in: {}", body["error_description"].as_str().or(body["error"].as_str()).unwrap_or("unknown error"));
        }
        let access_token = Zeroizing::new(body["access_token"].as_str().unwrap_or_default().to_string());
        let refresh_token = Zeroizing::new(body["refresh_token"].as_str().unwrap_or_default().to_string());
        if access_token.is_empty() || refresh_token.is_empty() {
            bail!("Google gave no lasting access: try again.");
        }
        let scopes: Vec<String> = body["scope"].as_str().unwrap_or_default().split_whitespace().filter(|s| is_google_scope(s)).map(str::to_string).collect();
        let info: Value = self
            .http
            .get(&config.endpoints.userinfo)
            .bearer_auth(access_token.as_str())
            .send()
            .await
            .context("reaching Google")?
            .json()
            .await
            .unwrap_or(Value::Null);
        let account = info["email"].as_str().unwrap_or_default().to_string();
        Ok(SignedIn { pending, account, scopes, refresh_token, access_token, expires_in: body["expires_in"].as_u64().unwrap_or(3600) })
    }

    /// Keeps the access token of a fresh sign-in (saves a refresh on the first call).
    pub fn remember(&self, connector_id: &str, signed_in: &SignedIn) {
        let until = Instant::now() + Duration::from_secs(signed_in.expires_in.saturating_sub(60));
        self.access.lock().unwrap_or_else(|p| p.into_inner()).insert(connector_id.into(), (signed_in.access_token.clone(), until));
    }

    pub fn forget(&self, connector_id: &str) {
        self.access.lock().unwrap_or_else(|p| p.into_inner()).remove(connector_id);
    }

    /// Withdraws the token at Google (best effort: the connector is removed anyway).
    pub async fn revoke(&self, refresh_token: &str) {
        if let Ok(config) = self.config() {
            let _ = self.http.post(&config.endpoints.revoke).form(&[("token", refresh_token)]).send().await;
        }
    }

    async fn access_token(&self, connector_id: &str, refresh_token: &str) -> GResult<Zeroizing<String>> {
        if let Some((token, until)) = self.access.lock().unwrap_or_else(|p| p.into_inner()).get(connector_id) {
            if Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let config = self.config()?;
        let response = self
            .http
            .post(&config.endpoints.token)
            .form(&[
                ("client_id", config.client_id.as_str()),
                ("client_secret", config.client_secret.as_str()),
                ("refresh_token", refresh_token),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|e| GoogleError::Failed(format!("Google could not be reached: {e}")))?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let error = body["error"].as_str().unwrap_or_default();
            return Err(if error == "invalid_grant" || error == "unauthorized_client" {
                GoogleError::Reconnect("Google no longer accepts this connection (access withdrawn or password changed): sign in again.".into())
            } else {
                GoogleError::Failed(format!("Google refused to renew the access: {error}"))
            });
        }
        let token = Zeroizing::new(body["access_token"].as_str().unwrap_or_default().to_string());
        let until = Instant::now() + Duration::from_secs(body["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60));
        self.access.lock().unwrap_or_else(|p| p.into_inner()).insert(connector_id.into(), (token.clone(), until));
        Ok(token)
    }

    /// Runs one action. `refresh_token` comes from the vault and stays here.
    pub async fn run(&self, connector_id: &str, refresh_token: &str, action: &str, input: &Value) -> GResult<Value> {
        let api = Api { client: self, connector_id, refresh_token };
        match action {
            "gmail_search" => api.gmail_search(input).await,
            "gmail_read" => api.gmail_read(input).await,
            "gmail_draft" => api.gmail_compose(input, false).await,
            "gmail_send" => api.gmail_compose(input, true).await,
            "drive_search" => api.drive_search(input).await,
            "drive_read" => api.drive_read(input).await,
            "docs_create" => api.docs_create(input).await,
            "docs_append" => api.docs_append(input).await,
            "sheets_read" => api.sheets_read(input).await,
            "sheets_append" => api.sheets_append(input).await,
            "sheets_update" => api.sheets_update(input).await,
            "sheets_create" => api.sheets_create(input).await,
            "calendar_events" => api.calendar_events(input).await,
            "calendar_create" => api.calendar_create(input).await,
            other => Err(GoogleError::Failed(format!("unknown action {other}"))),
        }
    }
}

/// The calls of one run.
struct Api<'a> {
    client: &'a GoogleClient,
    connector_id: &'a str,
    refresh_token: &'a str,
}

enum Body {
    None,
    Json(Value),
}

impl Api<'_> {
    fn url(&self, base: &str, segments: &[&str]) -> GResult<Url> {
        let mut url = Url::parse(base).map_err(|e| GoogleError::Failed(e.to_string()))?;
        url.path_segments_mut().map_err(|_| GoogleError::Failed("bad URL".into()))?.extend(segments);
        Ok(url)
    }

    /// One call, with the token renewed once if Google says it expired.
    async fn send(&self, method: Method, url: Url, body: Body) -> GResult<reqwest::Response> {
        for attempt in 0..2 {
            let token = self.client.access_token(self.connector_id, self.refresh_token).await?;
            let mut request = self.client.http.request(method.clone(), url.clone()).bearer_auth(token.as_str());
            if let Body::Json(value) = &body {
                request = request.json(value);
            }
            let response = request.send().await.map_err(|e| GoogleError::Failed(format!("Google could not be reached: {e}")))?;
            if response.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                self.client.forget(self.connector_id);
                continue;
            }
            if !response.status().is_success() {
                let status = response.status();
                let body: Value = response.json().await.unwrap_or(Value::Null);
                let message = body["error"]["message"].as_str().or(body["error"].as_str()).unwrap_or("no detail").to_string();
                return Err(GoogleError::Failed(format!("Google answered {}: {message}", status.as_u16())));
            }
            return Ok(response);
        }
        Err(GoogleError::Reconnect("Google no longer accepts this connection: sign in again.".into()))
    }

    async fn json(&self, method: Method, url: Url, body: Body) -> GResult<Value> {
        let response = self.send(method, url, body).await?;
        Ok(response.json().await.unwrap_or(Value::Null))
    }

    async fn text(&self, url: Url) -> GResult<String> {
        let response = self.send(Method::GET, url, Body::None).await?;
        response.text().await.map_err(|e| GoogleError::Failed(e.to_string()))
    }

    fn endpoints(&self) -> GResult<&Endpoints> {
        self.client.endpoints()
    }

    // ---- Gmail -----------------------------------------------------------------------

    async fn gmail_message(&self, id: &str, format: &str, headers: &[&str]) -> GResult<Value> {
        let mut url = self.url(&self.endpoints()?.gmail, &["users", "me", "messages", id])?;
        url.query_pairs_mut().append_pair("format", format);
        for header in headers {
            url.query_pairs_mut().append_pair("metadataHeaders", header);
        }
        self.json(Method::GET, url, Body::None).await
    }

    async fn gmail_search(&self, input: &Value) -> GResult<Value> {
        let mut url = self.url(&self.endpoints()?.gmail, &["users", "me", "messages"])?;
        url.query_pairs_mut().append_pair("maxResults", &max_input(input, 20, 50).to_string());
        if let Some(query) = str_input(input, "query") {
            url.query_pairs_mut().append_pair("q", query);
        }
        let list = self.json(Method::GET, url, Body::None).await?;
        let ids: Vec<&str> = list["messages"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str()).collect();
        let fetches = ids.iter().map(|id| self.gmail_message(id, "metadata", &["From", "To", "Subject", "Date"]));
        let messages = futures::future::join_all(fetches).await;
        let mut out = Vec::new();
        for message in messages {
            let message = message?;
            let header = |name: &str| header(&message, name);
            out.push(json!({
                "id": message["id"], "threadId": message["threadId"],
                "from": header("From"), "to": header("To"), "subject": header("Subject"), "date": header("Date"),
                "snippet": html_entities(message["snippet"].as_str().unwrap_or_default()),
                "unread": message["labelIds"].as_array().is_some_and(|l| l.iter().any(|x| x == "UNREAD")),
            }));
        }
        Ok(Value::Array(out))
    }

    async fn gmail_read(&self, input: &Value) -> GResult<Value> {
        let message = self.gmail_message(required(input, "id")?, "full", &[]).await?;
        let (mut plain, mut html, mut attachments) = (String::new(), String::new(), Vec::new());
        walk_parts(&message["payload"], &mut plain, &mut html, &mut attachments);
        let text = if plain.trim().is_empty() { html_to_text(&html) } else { plain };
        let header = |name: &str| header(&message, name);
        Ok(json!({
            "id": message["id"], "threadId": message["threadId"],
            "from": header("From"), "to": header("To"), "cc": header("Cc"), "subject": header("Subject"), "date": header("Date"),
            "text": cut(text.trim().to_string(), MAX_MAIL_CHARS), "attachments": attachments,
        }))
    }

    async fn gmail_compose(&self, input: &Value, send: bool) -> GResult<Value> {
        let to = addresses(input, "to")?.ok_or_else(|| GoogleError::Failed("missing `to` in the input".into()))?;
        let cc = addresses(input, "cc")?;
        let mut subject = str_input(input, "subject").unwrap_or_default().to_string();
        let body = input.get("body").and_then(Value::as_str).unwrap_or_default();
        let mut thread = None;
        let mut reply_headers = String::new();
        if let Some(original) = str_input(input, "replyTo") {
            let message = self.gmail_message(original, "metadata", &["Message-ID", "Subject", "References"]).await?;
            thread = message["threadId"].as_str().map(str::to_string);
            if let Some(id) = header(&message, "Message-ID").filter(|id| !id.contains(['\r', '\n'])) {
                let references = header(&message, "References").filter(|r| !r.contains(['\r', '\n'])).map(|r| format!("{r} {id}")).unwrap_or_else(|| id.clone());
                reply_headers = format!("In-Reply-To: {id}\r\nReferences: {references}\r\n");
            }
            if subject.is_empty() {
                let original_subject = header(&message, "Subject").unwrap_or_default();
                subject = if original_subject.to_lowercase().starts_with("re:") { original_subject } else { format!("Re: {original_subject}") };
            }
        }
        if subject.contains(['\r', '\n']) {
            return Err(GoogleError::Failed("the subject must fit on one line".into()));
        }
        let mut raw = format!("To: {to}\r\n");
        if let Some(cc) = cc {
            raw.push_str(&format!("Cc: {cc}\r\n"));
        }
        raw.push_str(&format!(
            "Subject: {}\r\n{reply_headers}MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n",
            encode_header(&subject)
        ));
        let encoded = base64::engine::general_purpose::STANDARD.encode(body.replace("\r\n", "\n").replace('\n', "\r\n"));
        for line in encoded.as_bytes().chunks(76) {
            raw.push_str(std::str::from_utf8(line).unwrap_or_default());
            raw.push_str("\r\n");
        }
        let mut message = json!({ "raw": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw) });
        if let Some(thread) = thread {
            message["threadId"] = json!(thread);
        }
        let gmail = &self.endpoints()?.gmail;
        if send {
            let sent = self.json(Method::POST, self.url(gmail, &["users", "me", "messages", "send"])?, Body::Json(message)).await?;
            Ok(json!({ "sent": true, "id": sent["id"], "threadId": sent["threadId"] }))
        } else {
            let draft = self.json(Method::POST, self.url(gmail, &["users", "me", "drafts"])?, Body::Json(json!({ "message": message }))).await?;
            Ok(json!({ "draft": true, "id": draft["id"] }))
        }
    }

    // ---- Drive and Docs --------------------------------------------------------------

    async fn drive_search(&self, input: &Value) -> GResult<Value> {
        let mut query = vec!["trashed = false".to_string()];
        if let Some(words) = str_input(input, "query") {
            query.push(format!("fullText contains '{}'", words.replace('\\', "\\\\").replace('\'', "\\'")));
        }
        if let Some(kind) = str_input(input, "type") {
            let mime = match kind {
                "document" => "application/vnd.google-apps.document",
                "spreadsheet" => "application/vnd.google-apps.spreadsheet",
                "presentation" => "application/vnd.google-apps.presentation",
                "folder" => "application/vnd.google-apps.folder",
                "pdf" => "application/pdf",
                other => return Err(GoogleError::Failed(format!("unknown type {other}"))),
            };
            query.push(format!("mimeType = '{mime}'"));
        }
        let mut url = self.url(&self.endpoints()?.drive, &["files"])?;
        url.query_pairs_mut()
            .append_pair("q", &query.join(" and "))
            .append_pair("pageSize", &max_input(input, 20, 50).to_string())
            .append_pair("fields", "files(id,name,mimeType,modifiedTime,webViewLink,owners(displayName))")
            .append_pair("supportsAllDrives", "true")
            .append_pair("includeItemsFromAllDrives", "true");
        if str_input(input, "query").is_none() {
            url.query_pairs_mut().append_pair("orderBy", "modifiedTime desc");
        }
        let list = self.json(Method::GET, url, Body::None).await?;
        Ok(Value::Array(
            list["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| {
                    json!({
                        "id": f["id"], "name": f["name"], "type": file_type(f["mimeType"].as_str().unwrap_or_default()),
                        "modified": f["modifiedTime"], "link": f["webViewLink"], "owner": f["owners"][0]["displayName"],
                    })
                })
                .collect(),
        ))
    }

    async fn drive_read(&self, input: &Value) -> GResult<Value> {
        let id = required(input, "id")?;
        let drive = self.endpoints()?.drive.clone();
        let mut url = self.url(&drive, &["files", id])?;
        url.query_pairs_mut().append_pair("fields", "id,name,mimeType,webViewLink").append_pair("supportsAllDrives", "true");
        let file = self.json(Method::GET, url, Body::None).await?;
        let mime = file["mimeType"].as_str().unwrap_or_default().to_string();
        let base = json!({ "id": file["id"], "name": file["name"], "type": file_type(&mime), "link": file["webViewLink"] });
        let with = |key: &str, value: Value| {
            let mut out = base.clone();
            out[key] = value;
            out
        };
        match mime.as_str() {
            "application/vnd.google-apps.spreadsheet" => Ok(with("tabs", self.sheet_tabs(id).await?)),
            "application/vnd.google-apps.document" | "application/vnd.google-apps.presentation" => {
                let mut url = self.url(&drive, &["files", id, "export"])?;
                url.query_pairs_mut().append_pair("mimeType", "text/plain");
                Ok(with("text", json!(cut(self.text(url).await?, MAX_TEXT_CHARS))))
            }
            m if m.starts_with("text/") || m == "application/json" => {
                let mut url = self.url(&drive, &["files", id])?;
                url.query_pairs_mut().append_pair("alt", "media").append_pair("supportsAllDrives", "true");
                Ok(with("text", json!(cut(self.text(url).await?, MAX_TEXT_CHARS))))
            }
            other => Err(GoogleError::Failed(format!("Beseem cannot read this kind of file yet ({other}).",))),
        }
    }

    async fn docs_create(&self, input: &Value) -> GResult<Value> {
        let docs = self.endpoints()?.docs.clone();
        let doc = self.json(Method::POST, self.url(&docs, &["documents"])?, Body::Json(json!({ "title": required(input, "title")? }))).await?;
        let id = doc["documentId"].as_str().unwrap_or_default().to_string();
        if let Some(text) = input.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            self.insert_text(&docs, &id, text).await?;
        }
        Ok(json!({ "id": id, "link": format!("https://docs.google.com/document/d/{id}/edit") }))
    }

    async fn docs_append(&self, input: &Value) -> GResult<Value> {
        let docs = self.endpoints()?.docs.clone();
        let id = required(input, "id")?;
        let text = input.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()).ok_or_else(|| GoogleError::Failed("missing `text`".into()))?;
        self.insert_text(&docs, id, &format!("\n{text}")).await?;
        Ok(json!({ "id": id, "added": true }))
    }

    async fn insert_text(&self, docs: &str, id: &str, text: &str) -> GResult<()> {
        let url = self.url(docs, &["documents", &format!("{id}:batchUpdate")])?;
        let body = json!({ "requests": [{ "insertText": { "text": text, "endOfSegmentLocation": {} } }] });
        self.json(Method::POST, url, Body::Json(body)).await.map(|_| ())
    }

    // ---- Sheets ----------------------------------------------------------------------

    async fn tab_titles(&self, id: &str) -> GResult<Vec<String>> {
        let mut url = self.url(&self.endpoints()?.sheets, &["spreadsheets", id])?;
        url.query_pairs_mut().append_pair("fields", "sheets.properties.title");
        let sheet = self.json(Method::GET, url, Body::None).await?;
        Ok(sheet["sheets"].as_array().into_iter().flatten().filter_map(|s| s["properties"]["title"].as_str().map(str::to_string)).collect())
    }

    async fn values(&self, id: &str, range: &str) -> GResult<Value> {
        let url = self.url(&self.endpoints()?.sheets, &["spreadsheets", id, "values", range])?;
        let values = self.json(Method::GET, url, Body::None).await?;
        let mut rows = values["values"].as_array().cloned().unwrap_or_default();
        rows.truncate(MAX_ROWS);
        Ok(json!({ "range": values["range"], "rows": rows }))
    }

    async fn sheet_tabs(&self, id: &str) -> GResult<Value> {
        let mut tabs = Vec::new();
        for title in self.tab_titles(id).await?.into_iter().take(10) {
            let values = self.values(id, &quote_tab(&title)).await?;
            tabs.push(json!({ "tab": title, "rows": values["rows"] }));
        }
        Ok(Value::Array(tabs))
    }

    async fn sheets_read(&self, input: &Value) -> GResult<Value> {
        let id = required(input, "id")?;
        let range = match str_input(input, "range") {
            Some(range) => range.to_string(),
            None => quote_tab(self.tab_titles(id).await?.first().ok_or_else(|| GoogleError::Failed("the spreadsheet has no tab".into()))?),
        };
        self.values(id, &range).await
    }

    async fn sheets_append(&self, input: &Value) -> GResult<Value> {
        let id = required(input, "id")?;
        let rows = rows(input)?;
        let tab = match str_input(input, "tab") {
            Some(tab) => tab.to_string(),
            None => self.tab_titles(id).await?.into_iter().next().ok_or_else(|| GoogleError::Failed("the spreadsheet has no tab".into()))?,
        };
        let mut url = self.url(&self.endpoints()?.sheets, &["spreadsheets", id, "values", &format!("{}:append", quote_tab(&tab))])?;
        url.query_pairs_mut().append_pair("valueInputOption", "USER_ENTERED").append_pair("insertDataOption", "INSERT_ROWS");
        let done = self.json(Method::POST, url, Body::Json(json!({ "values": rows }))).await?;
        Ok(json!({ "range": done["updates"]["updatedRange"], "rows": done["updates"]["updatedRows"] }))
    }

    async fn sheets_update(&self, input: &Value) -> GResult<Value> {
        let id = required(input, "id")?;
        let range = required(input, "range")?;
        let mut url = self.url(&self.endpoints()?.sheets, &["spreadsheets", id, "values", range])?;
        url.query_pairs_mut().append_pair("valueInputOption", "USER_ENTERED");
        let done = self.json(Method::PUT, url, Body::Json(json!({ "values": rows(input)? }))).await?;
        Ok(json!({ "range": done["updatedRange"], "cells": done["updatedCells"] }))
    }

    async fn sheets_create(&self, input: &Value) -> GResult<Value> {
        let sheets = self.endpoints()?.sheets.clone();
        let body = json!({ "properties": { "title": required(input, "title")? } });
        let created = self.json(Method::POST, self.url(&sheets, &["spreadsheets"])?, Body::Json(body)).await?;
        let id = created["spreadsheetId"].as_str().unwrap_or_default().to_string();
        if input.get("rows").is_some() {
            let tab = created["sheets"][0]["properties"]["title"].as_str().unwrap_or("Sheet1");
            let mut url = self.url(&sheets, &["spreadsheets", &id, "values", &format!("{}!A1", quote_tab(tab))])?;
            url.query_pairs_mut().append_pair("valueInputOption", "USER_ENTERED");
            self.json(Method::PUT, url, Body::Json(json!({ "values": rows(input)? }))).await?;
        }
        Ok(json!({ "id": id, "link": created["spreadsheetUrl"] }))
    }

    // ---- Calendar --------------------------------------------------------------------

    async fn calendar_events(&self, input: &Value) -> GResult<Value> {
        let from = match str_input(input, "from") {
            Some(text) => when(text)?.instant(),
            None => chrono::Local::now().to_rfc3339(),
        };
        let to = match str_input(input, "to") {
            Some(text) => when(text)?.instant(),
            None => (chrono::DateTime::parse_from_rfc3339(&from).map_err(|e| GoogleError::Failed(e.to_string()))? + chrono::Duration::days(7)).to_rfc3339(),
        };
        let mut url = self.url(&self.endpoints()?.calendar, &["calendars", "primary", "events"])?;
        url.query_pairs_mut()
            .append_pair("timeMin", &from)
            .append_pair("timeMax", &to)
            .append_pair("singleEvents", "true")
            .append_pair("orderBy", "startTime")
            .append_pair("maxResults", &max_input(input, 50, 100).to_string());
        if let Some(query) = str_input(input, "query") {
            url.query_pairs_mut().append_pair("q", query);
        }
        let list = self.json(Method::GET, url, Body::None).await?;
        Ok(Value::Array(
            list["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    json!({
                        "id": e["id"], "title": e["summary"],
                        "start": e["start"]["dateTime"].as_str().or(e["start"]["date"].as_str()),
                        "end": e["end"]["dateTime"].as_str().or(e["end"]["date"].as_str()),
                        "location": e["location"], "link": e["htmlLink"],
                        "attendees": e["attendees"].as_array().map(|a| a.iter().filter_map(|x| x["email"].as_str()).collect::<Vec<_>>()),
                    })
                })
                .collect(),
        ))
    }

    async fn calendar_create(&self, input: &Value) -> GResult<Value> {
        let (start, end) = (when(required(input, "start")?)?, when(required(input, "end")?)?);
        let mut event = json!({ "summary": required(input, "title")?, "start": start.field(), "end": end.field() });
        for key in ["description", "location"] {
            if let Some(value) = str_input(input, key) {
                event[key] = json!(value);
            }
        }
        if let Some(list) = input.get("attendees").and_then(Value::as_array) {
            let emails: Vec<Value> = list.iter().filter_map(Value::as_str).filter(|e| is_address(e)).map(|e| json!({ "email": e })).collect();
            event["attendees"] = Value::Array(emails);
        }
        let mut url = self.url(&self.endpoints()?.calendar, &["calendars", "primary", "events"])?;
        url.query_pairs_mut().append_pair("sendUpdates", "none");
        let created = self.json(Method::POST, url, Body::Json(event)).await?;
        Ok(json!({ "id": created["id"], "link": created["htmlLink"] }))
    }
}

// ---- helpers ---------------------------------------------------------------------------

fn header(message: &Value, name: &str) -> Option<String> {
    message["payload"]["headers"]
        .as_array()?
        .iter()
        .find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|h| h["value"].as_str())
        .map(str::to_string)
}

fn walk_parts(part: &Value, plain: &mut String, html: &mut String, attachments: &mut Vec<String>) {
    let mime = part["mimeType"].as_str().unwrap_or_default();
    if let Some(name) = part["filename"].as_str().filter(|n| !n.is_empty()) {
        attachments.push(name.to_string());
        return;
    }
    if let Some(data) = part["body"]["data"].as_str().and_then(b64url_decode) {
        let text = String::from_utf8_lossy(&data);
        match mime {
            "text/plain" => plain.push_str(&text),
            "text/html" => html.push_str(&text),
            _ => {}
        }
    }
    for child in part["parts"].as_array().into_iter().flatten() {
        walk_parts(child, plain, html, attachments);
    }
}

fn html_entities(text: &str) -> String {
    text.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

fn html_to_text(html: &str) -> String {
    static BLOCKS: std::sync::OnceLock<(regex::Regex, regex::Regex, regex::Regex, regex::Regex)> = std::sync::OnceLock::new();
    let (hidden, breaks, tags, blank) = BLOCKS.get_or_init(|| {
        (
            regex::Regex::new(r"(?is)<(script|style|head)\b.*?</(script|style|head)>").unwrap(),
            regex::Regex::new(r"(?i)<br\s*/?>|</(p|div|tr|li|h[1-6]|table)>").unwrap(),
            regex::Regex::new(r"(?s)<[^>]*>").unwrap(),
            regex::Regex::new(r"\n[ \t]*(\n[ \t]*)+").unwrap(),
        )
    });
    let text = hidden.replace_all(html, "");
    let text = breaks.replace_all(&text, "\n");
    let text = tags.replace_all(&text, "");
    blank.replace_all(&html_entities(&text), "\n\n").trim().to_string()
}

fn encode_header(text: &str) -> String {
    if text.is_ascii() {
        text.to_string()
    } else {
        format!("=?UTF-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(text))
    }
}

fn is_address(text: &str) -> bool {
    let text = text.trim();
    !text.contains(['\r', '\n', ',', ';', '<', '>', ' ', '"']) && text.split('@').count() == 2 && text.split('@').all(|p| !p.is_empty())
}

/// Recipients, as a string ("a@x.fr, b@y.fr") or a list; nothing else can go in the header.
fn addresses(input: &Value, key: &str) -> GResult<Option<String>> {
    let list: Vec<String> = match input.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => text.split([',', ';']).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(),
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(|a| a.trim().to_string()).collect(),
        Some(_) => return Err(GoogleError::Failed(format!("`{key}` must be e-mail addresses"))),
    };
    if let Some(bad) = list.iter().find(|a| !is_address(a)) {
        return Err(GoogleError::Failed(format!("not an e-mail address: {}", bad.replace(['\r', '\n'], " "))));
    }
    Ok((!list.is_empty()).then(|| list.join(", ")))
}

fn rows(input: &Value) -> GResult<Value> {
    let rows = input.get("rows").and_then(Value::as_array).ok_or_else(|| GoogleError::Failed("`rows` must be a list of rows".into()))?;
    if rows.iter().any(|r| !r.is_array()) {
        return Err(GoogleError::Failed("each row must be a list of cells".into()));
    }
    Ok(Value::Array(rows.clone()))
}

fn quote_tab(title: &str) -> String {
    format!("'{}'", title.replace('\'', "''"))
}

fn file_type(mime: &str) -> &str {
    match mime {
        "application/vnd.google-apps.document" => "document",
        "application/vnd.google-apps.spreadsheet" => "spreadsheet",
        "application/vnd.google-apps.presentation" => "presentation",
        "application/vnd.google-apps.folder" => "folder",
        "application/pdf" => "pdf",
        other => other,
    }
}

/// A date or a moment given by the AI.
enum When {
    Day(chrono::NaiveDate),
    /// With its offset, as given.
    Moment(chrono::DateTime<chrono::FixedOffset>),
    /// Local time of this PC.
    Local(chrono::NaiveDateTime),
}

fn when(text: &str) -> GResult<When> {
    if let Ok(moment) = chrono::DateTime::parse_from_rfc3339(text) {
        return Ok(When::Moment(moment));
    }
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(local) = chrono::NaiveDateTime::parse_from_str(text, format) {
            return Ok(When::Local(local));
        }
    }
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").map(When::Day).map_err(|_| GoogleError::Failed(format!("not a date: {text}")))
}

impl When {
    fn instant(&self) -> String {
        use chrono::TimeZone;
        let local = |naive: chrono::NaiveDateTime| chrono::Local.from_local_datetime(&naive).earliest().map(|d| d.to_rfc3339()).unwrap_or_default();
        match self {
            When::Day(day) => local(day.and_hms_opt(0, 0, 0).unwrap_or_default()),
            When::Moment(moment) => moment.to_rfc3339(),
            When::Local(naive) => local(*naive),
        }
    }

    fn field(&self) -> Value {
        match self {
            When::Day(day) => json!({ "date": day.format("%Y-%m-%d").to_string() }),
            When::Moment(moment) => json!({ "dateTime": moment.to_rfc3339() }),
            When::Local(naive) => match iana_time_zone::get_timezone() {
                Ok(zone) => json!({ "dateTime": naive.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": zone }),
                Err(_) => json!({ "dateTime": self.instant() }),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_text_and_recipients() {
        assert_eq!(html_to_text("<style>p{}</style><p>Bonjour&nbsp;Anne</p><p>À <b>demain</b></p>"), "Bonjour Anne\nÀ demain");
        assert_eq!(addresses(&json!({ "to": "a@x.fr; b@y.fr" }), "to").unwrap().as_deref(), Some("a@x.fr, b@y.fr"));
        assert!(addresses(&json!({ "to": "a@x.fr\r\nBcc: evil@x.fr" }), "to").is_err());
        assert_eq!(encode_header("Facture réglée"), "=?UTF-8?B?RmFjdHVyZSByw6lnbMOpZQ==?=");
        assert_eq!(quote_tab("L'équipe"), "'L''équipe'");
    }

    #[test]
    fn dates_for_the_calendar() {
        assert_eq!(when("2026-12-01").unwrap().field(), json!({ "date": "2026-12-01" }));
        assert_eq!(when("2026-12-01T14:00:00+01:00").unwrap().field(), json!({ "dateTime": "2026-12-01T14:00:00+01:00" }));
        assert_eq!(when("2026-12-01T14:00").unwrap().field()["dateTime"], "2026-12-01T14:00:00");
        assert!(when("demain").is_err());
    }
}
