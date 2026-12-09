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
pub(crate) use super::{addresses, cut, encode_header, html_entities, html_to_text, is_address, link_requests, max_input, percent, required, str_input};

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
    /// The client may ask for Google's restricted scopes (Gmail, all of Drive): only once
    /// it passed Google's paid security assessment, or for the user's own client.
    pub restricted: bool,
}

impl GoogleConfig {
    /// From BESEEM_GOOGLE_CLIENT_ID / BESEEM_GOOGLE_CLIENT_SECRET (at run time, or baked
    /// in at build time for released apps). BESEEM_GOOGLE_API replaces Google's hosts.
    pub fn from_env() -> Option<Self> {
        let read = |name: &str, built: Option<&'static str>| std::env::var(name).ok().or(built.map(str::to_string)).filter(|v| !v.trim().is_empty());
        let client_id = read("BESEEM_GOOGLE_CLIENT_ID", option_env!("BESEEM_GOOGLE_CLIENT_ID"))?;
        let client_secret = read("BESEEM_GOOGLE_CLIENT_SECRET", option_env!("BESEEM_GOOGLE_CLIENT_SECRET")).unwrap_or_default();
        let endpoints = std::env::var("BESEEM_GOOGLE_API").ok().map(|b| Endpoints::under(&b)).unwrap_or_else(Endpoints::google);
        let restricted = read("BESEEM_GOOGLE_RESTRICTED", option_env!("BESEEM_GOOGLE_RESTRICTED")).is_some_and(|v| v == "1" || v == "true");
        Some(Self { client_id, client_secret, endpoints, restricted })
    }
}

pub use super::{GResult, ServiceError as GoogleError};

/// A sign-in in progress (between the consent page and its answer).
#[derive(Debug, Clone)]
pub struct PendingSignIn {
    pub workspace_id: String,
    /// Signing in again for an existing connector.
    pub connector_id: Option<String>,
    /// The view whose card asked for it: the new connection is allowed for that view.
    pub view_id: Option<String>,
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





impl GoogleClient {
    pub fn new(config: Option<GoogleConfig>) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().unwrap_or_default();
        Self { config, http, pending: Mutex::new(HashMap::new()), access: Mutex::new(HashMap::new()) }
    }

    pub fn configured(&self) -> bool {
        self.config.is_some()
    }

    /// The products this copy of Beseem offers (none without a client).
    pub fn products(&self) -> Vec<&'static str> {
        self.config.as_ref().map(|c| google_products_offered(c.restricted)).unwrap_or_default()
    }

    fn config(&self) -> Result<&GoogleConfig> {
        self.config.as_ref().ok_or_else(|| anyhow!("google_not_configured"))
    }

    fn endpoints(&self) -> GResult<&Endpoints> {
        Ok(&self.config().map_err(GoogleError::from)?.endpoints)
    }

    /// The consent page to open in the user's browser.
    pub fn authorize_url(&self, workspace_id: &str, products: &[String], connector_id: Option<String>, view_id: Option<String>, redirect_uri: &str, login_hint: Option<&str>) -> Result<String> {
        let config = self.config()?;
        let mut scopes = vec!["openid", "email"];
        for product in products {
            let wanted = google_scopes(product, config.restricted);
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
            // The account chooser: the user may connect another account than the one signed in.
            .append_pair("prompt", "consent select_account");
        if let Some(hint) = login_hint {
            url.query_pairs_mut().append_pair("login_hint", hint);
        }
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending.retain(|_, p| p.created.elapsed() < SIGN_IN_VALIDITY);
        pending.insert(
            state,
            PendingSignIn { workspace_id: workspace_id.into(), connector_id, view_id, verifier, redirect_uri: redirect_uri.into(), created: Instant::now() },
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
            "docs_read" => api.docs_read(input).await,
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

impl GoogleClient {
    /// What changed since `cursor` for an event kind ("calendar.changed", "drive.changed"),
    /// and the new cursor. Without a cursor it only says where things are now.
    pub async fn poll(&self, connector_id: &str, refresh_token: &str, kind: &str, cursor: Option<&str>) -> GResult<(String, Vec<Value>)> {
        let api = Api { client: self, connector_id, refresh_token };
        match kind {
            "calendar.changed" => api.calendar_changes(cursor).await,
            "drive.changed" => api.drive_changes(cursor).await,
            other => Err(GoogleError::Failed(format!("unknown event {other}"))),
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
        let id = &file_id(required(input, "id")?);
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

    async fn docs_read(&self, input: &Value) -> GResult<Value> {
        let id = file_id(required(input, "id")?);
        let doc = self.json(Method::GET, self.url(&self.endpoints()?.docs, &["documents", &id])?, Body::None).await?;
        let mut text = String::new();
        doc_text(&doc["body"]["content"], &mut text);
        Ok(json!({
            "id": id, "name": doc["title"], "type": "document",
            "link": format!("https://docs.google.com/document/d/{id}/edit"), "text": cut(text.trim().to_string(), MAX_TEXT_CHARS),
        }))
    }

    async fn docs_append(&self, input: &Value) -> GResult<Value> {
        let docs = self.endpoints()?.docs.clone();
        let id = &file_id(required(input, "id")?);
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
        let id = &file_id(required(input, "id")?);
        let range = match str_input(input, "range") {
            Some(range) => range.to_string(),
            None => quote_tab(self.tab_titles(id).await?.first().ok_or_else(|| GoogleError::Failed("the spreadsheet has no tab".into()))?),
        };
        self.values(id, &range).await
    }

    async fn sheets_append(&self, input: &Value) -> GResult<Value> {
        let id = &file_id(required(input, "id")?);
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
        let id = &file_id(required(input, "id")?);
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

    /// Events added, changed or cancelled since the cursor (a time), at most 50.
    async fn calendar_changes(&self, cursor: Option<&str>) -> GResult<(String, Vec<Value>)> {
        // Taken before asking, so a change made meanwhile is seen next time (twice at
        // worst: an item's key carries its update time, it is reported once).
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        // Google refuses an `updatedMin` older than about four weeks: after a long break,
        // start again from now.
        let fresh = |c: &&str| chrono::DateTime::parse_from_rfc3339(c).is_ok_and(|t| chrono::Utc::now() - t.with_timezone(&chrono::Utc) < chrono::Duration::days(20));
        let Some(since) = cursor.filter(fresh) else { return Ok((now, vec![])) };
        let mut url = self.url(&self.endpoints()?.calendar, &["calendars", "primary", "events"])?;
        url.query_pairs_mut()
            .append_pair("updatedMin", since)
            .append_pair("showDeleted", "true")
            .append_pair("singleEvents", "true")
            .append_pair("orderBy", "updated")
            .append_pair("maxResults", "50");
        let list = self.json(Method::GET, url, Body::None).await?;
        let items = list["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                json!({
                    "id": e["id"], "title": e["summary"], "status": e["status"], "updated": e["updated"],
                    "start": e["start"]["dateTime"].as_str().or(e["start"]["date"].as_str()),
                    "end": e["end"]["dateTime"].as_str().or(e["end"]["date"].as_str()),
                    "location": e["location"], "link": e["htmlLink"],
                    "organizer": e["organizer"]["email"],
                })
            })
            .collect();
        Ok((now, items))
    }

    /// Files Beseem can see that changed since the cursor (Drive's page token), at most 50.
    async fn drive_changes(&self, cursor: Option<&str>) -> GResult<(String, Vec<Value>)> {
        let drive = self.endpoints()?.drive.clone();
        let Some(token) = cursor else {
            let mut url = self.url(&drive, &["changes", "startPageToken"])?;
            url.query_pairs_mut().append_pair("supportsAllDrives", "true");
            let start = self.json(Method::GET, url, Body::None).await?;
            let token = start["startPageToken"].as_str().ok_or_else(|| GoogleError::Failed("Drive gave no start token".into()))?;
            return Ok((token.to_string(), vec![]));
        };
        let mut url = self.url(&drive, &["changes"])?;
        url.query_pairs_mut()
            .append_pair("pageToken", token)
            .append_pair("pageSize", "50")
            .append_pair("supportsAllDrives", "true")
            .append_pair("includeItemsFromAllDrives", "true")
            .append_pair("fields", "nextPageToken,newStartPageToken,changes(fileId,removed,time,file(name,mimeType,modifiedTime,webViewLink,trashed))");
        let list = self.json(Method::GET, url, Body::None).await?;
        // More pages: the next check carries on from there.
        let next = list["newStartPageToken"].as_str().or(list["nextPageToken"].as_str()).unwrap_or(token).to_string();
        let items = list["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                let removed = c["removed"].as_bool().unwrap_or(false) || c["file"]["trashed"].as_bool().unwrap_or(false);
                json!({
                    "id": c["fileId"], "name": c["file"]["name"], "type": file_type(c["file"]["mimeType"].as_str().unwrap_or_default()),
                    "modified": c["file"]["modifiedTime"].as_str().or(c["time"].as_str()), "link": c["file"]["webViewLink"], "removed": removed,
                })
            })
            .collect();
        Ok((next, items))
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

// ---- links to Gmail --------------------------------------------------------------------

/// Where a Gmail e-mail opens, in the connected account (its thread's id, else its own:
/// Gmail opens the thread either way).
pub fn gmail_web_link(account: &str, id: &str) -> Option<String> {
    let id = id.trim();
    (!id.is_empty()).then(|| format!("https://mail.google.com/mail/u/?authuser={}#all/{}", percent(account), percent(id)))
}

fn link_of(account: &str, mail: &serde_json::Map<String, Value>) -> Option<String> {
    let id = |key: &str| mail.get(key).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    gmail_web_link(account, id("threadId").or(id("id"))?)
}

/// gmail_search and gmail_read answer with each e-mail's link (the client does not know
/// the account: the connector does).
pub fn add_web_links(account: &str, action: &str, output: &mut Value) {
    let add = |mail: &mut Value| {
        if let Some(mail) = mail.as_object_mut() {
            let link = link_of(account, mail);
            mail.insert("webLink".into(), json!(link));
        }
    };
    match (action, output) {
        ("gmail_search", Value::Array(mails)) => mails.iter_mut().for_each(add),
        ("gmail_read", mail) => add(mail),
        _ => {}
    }
}

/// gmail_links: the links of e-mails already known, without calling Google.
pub fn gmail_links(account: &str, input: &Value) -> GResult<Value> {
    let found = link_requests(input)?.into_iter().map(|mail| json!({ "id": mail.get("id").cloned().unwrap_or(Value::Null), "webLink": link_of(account, mail) }));
    Ok(Value::Array(found.collect()))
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






/// A file's id, from the id itself or a Docs, Sheets, Slides or Drive link.
fn file_id(text: &str) -> String {
    static LINK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let link = LINK.get_or_init(|| regex::Regex::new(r"(?:/d/|[?&]id=)([A-Za-z0-9_-]{10,})").unwrap());
    link.captures(text).map(|c| c[1].to_string()).unwrap_or_else(|| text.trim().to_string())
}

/// The text of a Google Doc's structure (paragraphs, tables, tables of contents).
fn doc_text(content: &Value, out: &mut String) {
    for element in content.as_array().into_iter().flatten() {
        for run in element["paragraph"]["elements"].as_array().into_iter().flatten() {
            out.push_str(run["textRun"]["content"].as_str().unwrap_or_default());
        }
        for row in element["table"]["tableRows"].as_array().into_iter().flatten() {
            let cells: Vec<String> = row["tableCells"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|cell| {
                    let mut text = String::new();
                    doc_text(&cell["content"], &mut text);
                    text.trim().replace('\n', " ")
                })
                .collect();
            out.push_str(&cells.join(" | "));
            out.push('\n');
        }
        doc_text(&element["tableOfContents"]["content"], out);
    }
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
    fn tabs_and_file_links() {
        assert_eq!(quote_tab("L'équipe"), "'L''équipe'");
        assert_eq!(file_id("https://docs.google.com/document/d/1AbC_def-GHIjkl/edit?tab=t.0"), "1AbC_def-GHIjkl");
        assert_eq!(file_id("https://drive.google.com/open?id=1AbC_def-GHIjkl"), "1AbC_def-GHIjkl");
        assert_eq!(file_id(" 1AbC_def-GHIjkl "), "1AbC_def-GHIjkl");
        let doc = json!([
            { "paragraph": { "elements": [{ "textRun": { "content": "Budget\n" } }] } },
            { "table": { "tableRows": [{ "tableCells": [
                { "content": [{ "paragraph": { "elements": [{ "textRun": { "content": "Loyer\n" } }] } }] },
                { "content": [{ "paragraph": { "elements": [{ "textRun": { "content": "1200\n" } }] } }] },
            ] }] } },
        ]);
        let mut text = String::new();
        doc_text(&doc, &mut text);
        assert_eq!(text, "Budget\nLoyer | 1200\n");
    }

    #[test]
    fn links_to_gmail() {
        let account = "anne@entreprise.fr";
        assert_eq!(gmail_web_link(account, "18c2f").as_deref(), Some("https://mail.google.com/mail/u/?authuser=anne%40entreprise.fr#all/18c2f"));
        assert_eq!(gmail_web_link(account, "a/../b").as_deref(), Some("https://mail.google.com/mail/u/?authuser=anne%40entreprise.fr#all/a%2F..%2Fb"));
        assert_eq!(gmail_web_link(account, " "), None);
        let mut found = json!([{ "id": "m1", "threadId": "t1" }, { "id": "m2" }]);
        add_web_links(account, "gmail_search", &mut found);
        assert_eq!(found[0]["webLink"], "https://mail.google.com/mail/u/?authuser=anne%40entreprise.fr#all/t1");
        assert_eq!(found[1]["webLink"], "https://mail.google.com/mail/u/?authuser=anne%40entreprise.fr#all/m2");
        let mut read = json!({ "id": "m1", "threadId": "t1", "text": "…" });
        add_web_links(account, "gmail_read", &mut read);
        assert_eq!(read["webLink"], "https://mail.google.com/mail/u/?authuser=anne%40entreprise.fr#all/t1");
        let mut other = json!({ "id": "d1" });
        add_web_links(account, "drive_read", &mut other);
        assert!(other.get("webLink").is_none());
        let links = gmail_links(account, &json!({ "mails": [{ "id": "m3" }, { "id": "" }] })).unwrap();
        assert_eq!(links, json!([{ "id": "m3", "webLink": "https://mail.google.com/mail/u/?authuser=anne%40entreprise.fr#all/m3" }, { "id": "", "webLink": null }]));
    }

    #[test]
    fn dates_for_the_calendar() {
        assert_eq!(when("2026-12-01").unwrap().field(), json!({ "date": "2026-12-01" }));
        assert_eq!(when("2026-12-01T14:00:00+01:00").unwrap().field(), json!({ "dateTime": "2026-12-01T14:00:00+01:00" }));
        assert_eq!(when("2026-12-01T14:00").unwrap().field()["dateTime"], "2026-12-01T14:00:00");
        assert!(when("demain").is_err());
    }
}
