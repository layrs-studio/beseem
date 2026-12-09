//! "Sign in with Microsoft" for Outlook.com, Hotmail and Microsoft 365 mailboxes:
//! Microsoft refuses passwords over IMAP and SMTP, so the mailbox connector signs in with
//! an OAuth token instead (XOAUTH2). A public client for installed apps: PKCE, the answer
//! comes back to Beseem's own local server, no secret. The refresh token stays in the
//! vault (Microsoft gives a new one now and then: it replaces the old one there).

use super::mail::{Security, Server};
use super::{GResult, ServiceError};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use reqwest::Url;
use serde_json::Value;
use sha2::Digest;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// What Beseem asks: who the user is, lasting access, IMAP and SMTP.
pub const SCOPES: &str = "openid email profile offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send";
/// The directory of personal Microsoft accounts (Outlook.com, Hotmail, Live).
const CONSUMER_TENANT: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
const SIGN_IN_VALIDITY: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone)]
pub struct MicrosoftConfig {
    pub client_id: String,
    /// Sign-in page and token endpoint.
    pub authorize: String,
    pub token: String,
    /// IMAP and SMTP servers instead of Microsoft's (tests).
    pub servers: Option<(Server, Server)>,
}

impl MicrosoftConfig {
    /// For a client id, with Microsoft's endpoints ("common": work and personal accounts).
    pub fn new(client_id: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            authorize: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(),
            token: "https://login.microsoftonline.com/common/oauth2/v2.0/token".into(),
            servers: None,
        }
    }

    /// From BESEEM_MICROSOFT_CLIENT_ID (at run time, or baked in at build time for
    /// released apps).
    pub fn from_env() -> Option<Self> {
        let id = std::env::var("BESEEM_MICROSOFT_CLIENT_ID").ok().or(option_env!("BESEEM_MICROSOFT_CLIENT_ID").map(str::to_string));
        id.filter(|v| !v.trim().is_empty()).map(|id| Self::new(id.trim()))
    }
}

/// A sign-in in progress (between Microsoft's page and its answer).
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

/// What Microsoft's page gave.
pub struct SignedIn {
    pub pending: PendingSignIn,
    pub address: String,
    pub refresh_token: Zeroizing<String>,
    /// A personal account (Outlook.com…) rather than a work or school one.
    pub consumer: bool,
}

#[derive(Default)]
pub struct MicrosoftAuth {
    config: Option<MicrosoftConfig>,
    http: reqwest::Client,
    pending: Mutex<HashMap<String, PendingSignIn>>,
    /// Access tokens by refresh token (its fingerprint), with their end of validity.
    access: Mutex<HashMap<String, (Zeroizing<String>, Instant)>>,
}

fn random_text(bytes: usize) -> String {
    use rand::RngCore;
    let mut raw = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut raw);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

fn print(text: &str) -> String {
    format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
}

/// The claims of an ID token, read without checking its signature: it comes straight
/// from Microsoft's token endpoint over TLS, in answer to Beseem's own request.
fn claims(id_token: &str) -> Option<Value> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

impl MicrosoftAuth {
    pub fn new(config: Option<MicrosoftConfig>) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().unwrap_or_default();
        Self { config, http, ..Default::default() }
    }

    pub fn configured(&self) -> bool {
        self.config.is_some()
    }

    fn config(&self) -> Result<&MicrosoftConfig> {
        self.config.as_ref().ok_or_else(|| anyhow!("microsoft_not_configured"))
    }

    /// The IMAP and SMTP servers of a Microsoft mailbox.
    pub fn servers(&self, consumer: bool) -> (Server, Server) {
        if let Some(servers) = self.config.as_ref().and_then(|c| c.servers.clone()) {
            return servers;
        }
        let smtp = if consumer { "smtp-mail.outlook.com" } else { "smtp.office365.com" };
        (
            Server { host: "outlook.office365.com".into(), port: 993, security: Security::Tls },
            Server { host: smtp.into(), port: 587, security: Security::Starttls },
        )
    }

    /// Microsoft's sign-in page, to open in the user's browser.
    pub fn authorize_url(&self, workspace_id: &str, connector_id: Option<String>, view_id: Option<String>, redirect_uri: &str, login_hint: Option<&str>) -> Result<String> {
        let config = self.config()?;
        let verifier = random_text(48);
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
        let state = random_text(32);
        let mut url = Url::parse(&config.authorize)?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("client_id", &config.client_id)
                .append_pair("response_type", "code")
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("response_mode", "query")
                .append_pair("scope", SCOPES)
                .append_pair("state", &state)
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("prompt", "select_account");
            if let Some(hint) = login_hint {
                query.append_pair("login_hint", hint);
            }
        }
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending.retain(|_, p| p.created.elapsed() < SIGN_IN_VALIDITY);
        pending.insert(state, PendingSignIn { workspace_id: workspace_id.into(), connector_id, view_id, verifier, redirect_uri: redirect_uri.into(), created: Instant::now() });
        Ok(url.to_string())
    }

    /// The sign-in page's answer: exchanges the code for tokens (once per sign-in).
    pub async fn complete(&self, state: &str, code: &str) -> Result<SignedIn> {
        let config = self.config()?;
        let pending = self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(state);
        let pending = pending.filter(|p| p.created.elapsed() < SIGN_IN_VALIDITY).ok_or_else(|| anyhow!("unknown_sign_in"))?;
        let response = self
            .http
            .post(&config.token)
            .form(&[
                ("client_id", config.client_id.as_str()),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", pending.redirect_uri.as_str()),
                ("code_verifier", pending.verifier.as_str()),
                ("scope", SCOPES),
            ])
            .send()
            .await
            .context("reaching Microsoft")?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            bail!("Microsoft refused the sign-in: {}", body["error_description"].as_str().or(body["error"].as_str()).unwrap_or("unknown error"));
        }
        let refresh_token = Zeroizing::new(body["refresh_token"].as_str().unwrap_or_default().to_string());
        let access_token = Zeroizing::new(body["access_token"].as_str().unwrap_or_default().to_string());
        if refresh_token.is_empty() || access_token.is_empty() {
            bail!("Microsoft gave no lasting access: try again.");
        }
        let claims = body["id_token"].as_str().and_then(claims).unwrap_or(Value::Null);
        let address = claims["email"].as_str().or(claims["preferred_username"].as_str()).unwrap_or_default().trim().to_lowercase();
        if !super::is_address(&address) {
            bail!("Microsoft did not say which address this account has.");
        }
        let consumer = claims["tid"].as_str() == Some(CONSUMER_TENANT);
        let until = Instant::now() + Duration::from_secs(body["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60));
        self.access.lock().unwrap_or_else(|p| p.into_inner()).insert(print(&refresh_token), (access_token, until));
        Ok(SignedIn { pending, address, refresh_token, consumer })
    }

    /// An access token for a refresh token, and the new refresh token when Microsoft
    /// gave one (to keep in the vault instead of the old one).
    pub async fn access_token(&self, refresh_token: &str) -> GResult<(Zeroizing<String>, Option<Zeroizing<String>>)> {
        if let Some((token, until)) = self.access.lock().unwrap_or_else(|p| p.into_inner()).get(&print(refresh_token)) {
            if Instant::now() < *until {
                return Ok((token.clone(), None));
            }
        }
        let config = self.config().map_err(ServiceError::from)?;
        let response = self
            .http
            .post(&config.token)
            .form(&[("client_id", config.client_id.as_str()), ("grant_type", "refresh_token"), ("refresh_token", refresh_token), ("scope", SCOPES)])
            .send()
            .await
            .map_err(|e| ServiceError::Failed(format!("Microsoft could not be reached: {e}")))?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let error = body["error"].as_str().unwrap_or_default();
            return Err(if error == "invalid_grant" || error == "unauthorized_client" || error == "interaction_required" {
                ServiceError::Reconnect("Microsoft no longer accepts this connection (access withdrawn or password changed): sign in again.".into())
            } else {
                ServiceError::Failed(format!("Microsoft refused to renew the access: {error}"))
            });
        }
        let token = Zeroizing::new(body["access_token"].as_str().unwrap_or_default().to_string());
        if token.is_empty() {
            return Err(ServiceError::Failed("Microsoft gave no access token.".into()));
        }
        let renewed = body["refresh_token"].as_str().filter(|r| !r.is_empty() && *r != refresh_token).map(|r| Zeroizing::new(r.to_string()));
        let until = Instant::now() + Duration::from_secs(body["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60));
        let key = print(renewed.as_deref().map(String::as_str).unwrap_or(refresh_token));
        self.access.lock().unwrap_or_else(|p| p.into_inner()).insert(key, (token.clone(), until));
        Ok((token, renewed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_token_claims() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"preferred_username":"Anne@Outlook.fr","tid":"9188040d-6c67-4c5b-b112-36a304b66dad"}"#);
        let read = claims(&format!("x.{payload}.y")).unwrap();
        assert_eq!(read["preferred_username"], "Anne@Outlook.fr");
        assert!(claims("not a token").is_none());
    }
}
