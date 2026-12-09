//! The mailbox connector: any mailbox reached with IMAP (search, read, drafts) and SMTP
//! (send), signed in with the address and an app password. Gmail included: Google's own
//! API would need restricted scopes, hence its paid security assessment (see
//! `beseem_core::services`). The password stays in the vault; neither the AI nor a
//! canvas ever sees it. Every action opens its own connection and closes it.

use super::{addresses, cut, encode_header, html_to_text, link_requests, max_input, percent, required, str_input, GResult, ServiceError};
use anyhow::{anyhow, bail, Result};
use async_imap::types::{Fetch, Flag, NameAttribute};
use base64::Engine;
use futures::TryStreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use zeroize::Zeroizing;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_MAIL_CHARS: usize = 50_000;
/// What a search downloads of each e-mail (headers and the start of the text).
const SEARCH_BYTES: usize = 32_768;
/// What a reading downloads at most (the attachments' names come with it).
const READ_BYTES: usize = 8_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Security {
    /// TLS from the start (IMAP 993, SMTP 465).
    Tls,
    /// Plain, then STARTTLS before anything else (SMTP 587).
    Starttls,
    /// No encryption: only for a server on this machine (tests).
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
}

/// A mailbox's settings, kept in the vault as one secret (JSON).
#[derive(Clone, Serialize, Deserialize)]
pub struct MailSettings {
    pub address: String,
    /// The app password, or Microsoft's refresh token for a mailbox signed in with Microsoft.
    pub password: String,
    pub imap: Server,
    pub smtp: Server,
    /// Signed in with Microsoft: sign-ins use an access token (XOAUTH2).
    #[serde(default)]
    pub microsoft: bool,
    /// `password` holds an access token now (never kept).
    #[serde(skip)]
    bearer: bool,
}

impl Drop for MailSettings {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.password.zeroize();
    }
}

impl std::fmt::Debug for MailSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MailSettings").field("address", &self.address).field("imap", &self.imap).field("smtp", &self.smtp).finish_non_exhaustive()
    }
}

impl MailSettings {
    pub fn to_secret(&self) -> Zeroizing<String> {
        Zeroizing::new(serde_json::to_string(self).unwrap_or_default())
    }

    pub fn from_secret(secret: &str) -> Result<Self> {
        serde_json::from_str(secret).map_err(|_| anyhow!("the mailbox's settings are damaged: connect it again"))
    }
}

/// What the user typed to connect a mailbox (hosts only for providers Beseem does not know).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailInput {
    pub address: String,
    pub password: String,
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
}

fn tls(host: &str, port: u16) -> Server {
    Server { host: host.into(), port, security: Security::Tls }
}

/// Servers of the common providers that accept app passwords, by the address's domain.
pub fn known_servers(domain: &str) -> Option<(Server, Server)> {
    let starttls = |host: &str| Server { host: host.into(), port: 587, security: Security::Starttls };
    Some(match domain {
        "gmail.com" | "googlemail.com" => (tls("imap.gmail.com", 993), tls("smtp.gmail.com", 465)),
        "icloud.com" | "me.com" | "mac.com" => (tls("imap.mail.me.com", 993), starttls("smtp.mail.me.com")),
        "yahoo.com" | "yahoo.fr" | "ymail.com" => (tls("imap.mail.yahoo.com", 993), tls("smtp.mail.yahoo.com", 465)),
        "fastmail.com" | "fastmail.fm" => (tls("imap.fastmail.com", 993), tls("smtp.fastmail.com", 465)),
        "free.fr" => (tls("imap.free.fr", 993), tls("smtp.free.fr", 465)),
        "orange.fr" | "wanadoo.fr" => (tls("imap.orange.fr", 993), tls("smtp.orange.fr", 465)),
        "laposte.net" => (tls("imap.laposte.net", 993), tls("smtp.laposte.net", 465)),
        "gmx.fr" | "gmx.com" | "gmx.net" => (tls("imap.gmx.com", 993), tls("mail.gmx.com", 465)),
        _ => return None,
    })
}

/// Microsoft's consumer mailboxes refuse passwords over IMAP and SMTP since 2024.
fn is_microsoft(domain: &str) -> bool {
    ["outlook.", "hotmail.", "live.", "msn.com"].iter().any(|p| domain.starts_with(p))
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn valid_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= 253 && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// The settings for what the user typed. Errors are codes, translated by the app.
pub fn settings_for(input: &MailInput) -> Result<MailSettings> {
    let address = input.address.trim().to_lowercase();
    if !super::is_address(&address) {
        bail!("mail_invalid_address");
    }
    let password: String = input.password.chars().filter(|c| !c.is_whitespace()).collect();
    if password.is_empty() {
        bail!("mail_password_required");
    }
    let domain = address.rsplit('@').next().unwrap_or_default();
    let server = |host: &Option<String>, port: Option<u16>, default_port: u16| -> Result<Option<Server>> {
        let Some(typed) = host.as_deref().map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()) else { return Ok(None) };
        // "smtp.exemple.fr:587": the port can come with the host.
        let (host, typed_port) = match typed.rsplit_once(':') {
            Some((host, port)) => (host.to_string(), Some(port.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| anyhow!("mail_invalid_host"))?)),
            None => (typed, None),
        };
        if !valid_host(&host) {
            bail!("mail_invalid_host");
        }
        let port = port.or(typed_port).unwrap_or(default_port);
        let security = if is_loopback(&host) && port != 993 && port != 465 {
            Security::Plain
        } else if port == 587 || port == 143 || port == 25 {
            Security::Starttls
        } else {
            Security::Tls
        };
        Ok(Some(Server { host, port, security }))
    };
    let imap = server(&input.imap_host, input.imap_port, 993)?;
    let smtp = server(&input.smtp_host, input.smtp_port, 465)?;
    if imap.as_ref().is_some_and(|s| s.security == Security::Starttls) {
        bail!("mail_invalid_host");
    }
    let (imap, smtp) = match (imap, smtp, known_servers(domain)) {
        (Some(imap), Some(smtp), _) => (imap, smtp),
        (imap, smtp, Some((known_imap, known_smtp))) => (imap.unwrap_or(known_imap), smtp.unwrap_or(known_smtp)),
        _ if is_microsoft(domain) => bail!("mail_microsoft_unsupported"),
        _ => bail!("mail_hosts_needed"),
    };
    Ok(MailSettings { address, password, imap, smtp, microsoft: false, bearer: false })
}

impl MailSettings {
    /// A mailbox signed in with Microsoft: `refresh_token` is kept as its password.
    pub fn microsoft(address: String, refresh_token: &str, (imap, smtp): (Server, Server)) -> Self {
        Self { address, password: refresh_token.to_string(), imap, smtp, microsoft: true, bearer: false }
    }
}

// ---- links to the webmail ------------------------------------------------------------

/// Where a mailbox's e-mails open in a browser, found from its settings (no network).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Webmail {
    /// Gmail, gmail.com or Google Workspace: a search on the Message-ID finds the e-mail.
    Gmail,
    /// Yahoo Mail: a search on the subject, the closest its addresses come to one e-mail.
    Yahoo,
    /// No address opens one e-mail. Outlook: over IMAP there is no Outlook id, which its
    /// reading links need, and its search links are not documented (reported broken).
    /// iCloud has none; other providers are unknown.
    None,
}

impl MailSettings {
    pub fn webmail(&self) -> Webmail {
        if self.microsoft {
            return Webmail::None;
        }
        let host = self.imap.host.to_ascii_lowercase();
        match host.as_str() {
            "imap.gmail.com" | "imap.googlemail.com" => Webmail::Gmail,
            _ if host.ends_with(".yahoo.com") => Webmail::Yahoo,
            _ => Webmail::None,
        }
    }

    /// Where one e-mail opens in the mailbox's webmail (None: read it in Beseem).
    pub fn web_link(&self, message_id: Option<&str>, subject: Option<&str>) -> Option<String> {
        web_link(self.webmail(), &self.address, message_id, subject)
    }
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

pub fn web_link(webmail: Webmail, address: &str, message_id: Option<&str>, subject: Option<&str>) -> Option<String> {
    match webmail {
        Webmail::Gmail => {
            let id = filled(message_id)?.trim_start_matches('<').trim_end_matches('>');
            (!id.is_empty()).then(|| format!("https://mail.google.com/mail/u/?authuser={}#search/rfc822msgid:{}", percent(address), percent(id)))
        }
        Webmail::Yahoo => filled(subject).map(|s| format!("https://mail.yahoo.com/d/search/keyword={}", percent(s))),
        Webmail::None => None,
    }
}

/// mail_links: the links of e-mails already known (their Message-ID and subject).
fn links(settings: &MailSettings, input: &Value) -> GResult<Value> {
    let found = link_requests(input)?.into_iter().map(|mail| {
        let text = |key: &str| mail.get(key).and_then(Value::as_str);
        json!({ "id": mail.get("id").cloned().unwrap_or(Value::Null), "webLink": settings.web_link(text("messageId"), text("subject")) })
    });
    Ok(Value::Array(found.collect()))
}

/// XOAUTH2 for IMAP's AUTHENTICATE (async-imap encodes it in base64).
struct XOAuth2<'a> {
    user: &'a str,
    token: &'a str,
}

impl async_imap::Authenticator for XOAuth2<'_> {
    type Response = String;
    fn process(&mut self, _challenge: &[u8]) -> String {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

// ---- connections ---------------------------------------------------------------------

trait Stream: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug> Stream for T {}

type Session = async_imap::Session<Box<dyn Stream>>;

fn tls_config() -> Arc<tokio_rustls::rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<tokio_rustls::rustls::ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = tokio_rustls::rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
            let config = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("ring supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

fn unreachable(server: &Server, error: impl std::fmt::Display) -> ServiceError {
    ServiceError::Failed(format!("The mail server {} could not be reached: {error}", server.host))
}

/// Connects (and does the TLS handshake) within CONNECT_TIMEOUT.
async fn open(server: &Server) -> GResult<Box<dyn Stream>> {
    tokio::time::timeout(CONNECT_TIMEOUT, open_now(server)).await.map_err(|_| unreachable(server, "no answer"))?
}

async fn open_now(server: &Server) -> GResult<Box<dyn Stream>> {
    if server.security == Security::Plain && !is_loopback(&server.host) {
        return Err(ServiceError::Failed("an unencrypted connection is only allowed to this machine".into()));
    }
    let tcp = tokio::net::TcpStream::connect((server.host.as_str(), server.port)).await.map_err(|e| unreachable(server, e))?;
    match server.security {
        Security::Plain => Ok(Box::new(tcp)),
        Security::Tls => {
            let name = tokio_rustls::rustls::pki_types::ServerName::try_from(server.host.clone()).map_err(|e| unreachable(server, e))?;
            let stream = tokio_rustls::TlsConnector::from(tls_config()).connect(name, tcp).await.map_err(|e| unreachable(server, e))?;
            Ok(Box::new(stream))
        }
        Security::Starttls => Err(ServiceError::Failed("IMAP needs TLS from the start (port 993)".into())),
    }
}

/// What the server refused, worded for the user (an app password is the usual cause).
fn refused() -> ServiceError {
    ServiceError::Reconnect(
        "The mail server refused the address or the app password (it may have been withdrawn): connect the mailbox again.".into(),
    )
}

fn is_temporary(refusal: &str) -> bool {
    ["UNAVAILABLE", "SERVERBUG", "INUSE", "LIMIT"].iter().any(|code| refusal.contains(code))
}

fn imap_error(error: async_imap::error::Error) -> ServiceError {
    ServiceError::Failed(format!("The mail server answered: {error}"))
}

async fn timed<T>(future: impl std::future::Future<Output = async_imap::error::Result<T>>) -> GResult<T> {
    tokio::time::timeout(COMMAND_TIMEOUT, future).await.map_err(|_| ServiceError::Failed("The mail server took too long to answer.".into()))?.map_err(imap_error)
}

async fn sign_in(settings: &MailSettings) -> GResult<Session> {
    let stream = open(&settings.imap).await?;
    let mut client = async_imap::Client::new(stream);
    let greeting = tokio::time::timeout(CONNECT_TIMEOUT, client.read_response()).await.map_err(|_| unreachable(&settings.imap, "no greeting"))?;
    if !matches!(greeting, Ok(Some(_))) {
        return Err(unreachable(&settings.imap, "no greeting"));
    }
    let signed_in = if settings.bearer {
        let auth = XOAuth2 { user: &settings.address, token: &settings.password };
        tokio::time::timeout(COMMAND_TIMEOUT, client.authenticate("XOAUTH2", auth)).await
    } else {
        tokio::time::timeout(COMMAND_TIMEOUT, client.login(&settings.address, &settings.password)).await
    };
    match signed_in {
        Err(_) => Err(unreachable(&settings.imap, "no answer to the sign-in")),
        Ok(Ok(session)) => Ok(session),
        // A refusal means the password, unless the server says it is only unavailable now (RFC 5530).
        Ok(Err((async_imap::error::Error::No(text), _))) if !is_temporary(&text) => Err(refused()),
        Ok(Err((error, _))) => Err(imap_error(error)),
    }
}

/// The folders that matter, found by their special use (names differ by language).
struct Folders {
    /// Where searches run: every e-mail (Gmail's "All Mail"), else the inbox.
    search: String,
    drafts: Option<String>,
    sent: Option<String>,
}

async fn folders(session: &mut Session) -> GResult<Folders> {
    let names: Vec<_> = timed(async { session.list(None, Some("*")).await?.try_collect::<Vec<_>>().await }).await?;
    let find = |wanted: &NameAttribute| names.iter().find(|n| n.attributes().contains(wanted)).map(|n| n.name().to_string());
    Ok(Folders {
        search: find(&NameAttribute::All).unwrap_or_else(|| "INBOX".into()),
        drafts: find(&NameAttribute::Drafts),
        sent: find(&NameAttribute::Sent),
    })
}

async fn is_gmail(session: &mut Session) -> GResult<bool> {
    Ok(timed(session.capabilities()).await?.has_str("X-GM-EXT-1"))
}

async fn close(mut session: Session) {
    let _ = tokio::time::timeout(Duration::from_secs(5), session.logout()).await;
}

// ---- searching -----------------------------------------------------------------------

/// One argument of an IMAP SEARCH: an atom as is, or a string (quoted when ASCII, sent
/// as a literal otherwise: IMAP4rev1 quoted strings are 7-bit).
#[derive(Debug, Clone, PartialEq)]
enum Arg {
    Atom(String),
    Str(String),
}

fn atom(text: impl Into<String>) -> Arg {
    Arg::Atom(text.into())
}

/// CR and LF cannot be in a quoted string nor in a search: they become spaces.
fn string(text: &str) -> Arg {
    Arg::Str(text.replace(['\r', '\n'], " "))
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The command in pieces: each piece but the last ends with a literal's `{size}`, and the
/// next piece starts with that literal's bytes (sent once the server said "go on").
fn search_command(args: &[Arg]) -> Vec<String> {
    let utf8 = args.iter().any(|a| matches!(a, Arg::Str(t) if !t.is_ascii()));
    let mut pieces = vec![if utf8 { "UID SEARCH CHARSET UTF-8".to_string() } else { "UID SEARCH".to_string() }];
    for arg in args {
        let current = pieces.last_mut().expect("one piece at least");
        match arg {
            Arg::Atom(atom) => {
                current.push(' ');
                current.push_str(atom);
            }
            Arg::Str(text) if text.is_ascii() => {
                current.push(' ');
                current.push_str(&quoted(text));
            }
            Arg::Str(text) => {
                current.push_str(&format!(" {{{}}}", text.len()));
                pieces.push(text.clone());
            }
        }
    }
    pieces
}

fn imap_date(date: chrono::NaiveDate) -> String {
    date.format("%-d-%b-%Y").to_string()
}

/// Splits a Gmail-style query into terms, keeping "quoted phrases" whole.
fn terms(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for c in query.chars() {
        match c {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// A day count such as `7d`, `2w`, `3m`, `1y` (up to about 100 years).
fn days(text: &str) -> Option<i64> {
    let unit = text.chars().last()?;
    let number = text.strip_suffix(unit)?;
    let n: i64 = number.parse().ok().filter(|n| (0..=36_500).contains(n))?;
    Some(match unit {
        'd' => n,
        'w' => n * 7,
        'm' => n * 30,
        'y' => n * 365,
        _ => return None,
    })
}

/// The IMAP SEARCH criteria for a Gmail-style query on a mailbox that is not Gmail.
fn imap_criteria(query: &str, today: chrono::NaiveDate) -> Vec<Arg> {
    let mut criteria = Vec::new();
    for term in terms(query) {
        let (key, value) = match term.split_once(':') {
            Some((key, value)) if !value.is_empty() => (key.to_lowercase(), value.to_string()),
            _ => (String::new(), term.clone()),
        };
        let date = |text: &str| chrono::NaiveDate::parse_from_str(&text.replace('-', "/"), "%Y/%m/%d").ok();
        let ago = |n: i64| today.checked_sub_signed(chrono::Duration::days(n)).map(imap_date);
        let criterion = match (key.as_str(), value.to_lowercase().as_str()) {
            ("from", _) => vec![atom("FROM"), string(&value)],
            ("to", _) => vec![atom("TO"), string(&value)],
            ("cc", _) => vec![atom("CC"), string(&value)],
            ("subject", _) => vec![atom("SUBJECT"), string(&value)],
            ("is", "unread") => vec![atom("UNSEEN")],
            ("is", "read") => vec![atom("SEEN")],
            ("is", "starred") | ("is", "flagged") => vec![atom("FLAGGED")],
            ("newer_than", v) => match days(v).and_then(ago) {
                Some(d) => vec![atom("SINCE"), atom(d)],
                None => continue,
            },
            ("older_than", v) => match days(v).and_then(ago) {
                Some(d) => vec![atom("BEFORE"), atom(d)],
                None => continue,
            },
            ("after", v) | ("since", v) => match date(v) {
                Some(d) => vec![atom("SINCE"), atom(imap_date(d))],
                None => continue,
            },
            ("before", v) => match date(v) {
                Some(d) => vec![atom("BEFORE"), atom(imap_date(d))],
                None => continue,
            },
            // Gmail's other operators (has:, in:, label:…) have no IMAP equivalent.
            ("has", _) | ("in", _) | ("label", _) | ("category", _) => continue,
            _ => vec![atom("TEXT"), string(&term)],
        };
        criteria.extend(criterion);
    }
    if criteria.is_empty() {
        vec![atom("ALL")]
    } else {
        criteria
    }
}

fn search_criteria(query: Option<&str>, gmail: bool) -> Vec<Arg> {
    match query {
        None => vec![atom("ALL")],
        Some(query) if gmail => vec![atom("X-GM-RAW"), string(query)],
        Some(query) => imap_criteria(query, chrono::Local::now().date_naive()),
    }
}

/// UID SEARCH, with literals for non-ASCII words, and the server's refusal reported
/// (async-imap's own `uid_search` reads a refusal as "nothing found").
async fn uid_search(session: &mut Session, args: &[Arg]) -> GResult<Vec<u32>> {
    use async_imap::error::Error;
    use async_imap::imap_proto::{MailboxDatum, Response, Status};
    let pieces = search_command(args);
    timed(async {
        let tag = session.run_command(&pieces[0]).await?;
        for piece in &pieces[1..] {
            loop {
                let response = session.read_response().await?.ok_or(Error::ConnectionLost)?;
                match response.parsed() {
                    Response::Continue { .. } => break,
                    Response::Done { tag: done, outcome, .. } if *done == tag => {
                        return Err(Error::No(format!("the search was refused: {outcome:?}")));
                    }
                    _ => {}
                }
            }
            session.run_command_untagged(piece).await?;
        }
        let mut uids = Vec::new();
        loop {
            let response = session.read_response().await?.ok_or(Error::ConnectionLost)?;
            match response.parsed() {
                Response::MailboxData(MailboxDatum::Search(found)) => uids.extend(found.iter().copied()),
                Response::Done { tag: done, status, outcome, .. } if *done == tag => {
                    return match status {
                        Status::Ok => Ok(uids),
                        _ => Err(Error::No(format!("the search was refused: {outcome:?}"))),
                    };
                }
                _ => {}
            }
        }
    })
    .await
}

/// Where an e-mail is: its folder, the folder's UIDVALIDITY and the e-mail's UID.
#[derive(Debug, Clone, PartialEq)]
struct MailRef {
    folder: String,
    validity: u32,
    uid: u32,
}

/// An e-mail's id for the AI (the folder in base64url: it never contains a dot).
fn mail_id(folder: &str, validity: u32, uid: u32) -> String {
    format!("{}.{validity}.{uid}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(folder))
}

fn parse_id(id: &str) -> GResult<MailRef> {
    let bad = || ServiceError::Failed(format!("not an e-mail id from mail_search: {id}"));
    let mut parts = id.trim().rsplitn(3, '.');
    let uid = parts.next().and_then(|u| u.parse().ok()).ok_or_else(bad)?;
    let validity = parts.next().and_then(|v| v.parse().ok()).filter(|v| *v != 0).ok_or_else(bad)?;
    let folder = parts
        .next()
        .and_then(|f| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(f).ok())
        .and_then(|f| String::from_utf8(f).ok())
        .filter(|f| !f.is_empty() && !f.contains(['\r', '\n']))
        .ok_or_else(bad)?;
    Ok(MailRef { folder, validity, uid })
}

fn address_list(list: Option<mail_parser::AddressList>) -> Option<String> {
    let list = list?;
    let mailboxes = list.iter().flat_map(|a| match a {
        mail_parser::Address::Mailbox(m) => vec![m],
        mail_parser::Address::Group(g) => g.mailboxes().collect(),
    });
    let shown: Vec<String> = mailboxes
        .map(|a| match (a.name(), a.address()) {
            (Some(name), Some(address)) => format!("{name} <{address}>"),
            (None, Some(address)) => address.to_string(),
            (Some(name), None) => name.to_string(),
            (None, None) => String::new(),
        })
        .filter(|a| !a.is_empty())
        .collect();
    (!shown.is_empty()).then(|| shown.join(", "))
}

/// The e-mail's text: its plain-text part, else its HTML part as text.
fn text_of(message: &mail_parser::Message) -> String {
    let text = match message.text_bodies().next() {
        Some(_) => message.body_text(0).map(|t| t.to_string()).unwrap_or_default(),
        None => message.body_html(0).map(|html| html_to_text(&html)).unwrap_or_default(),
    };
    text.replace('\u{a0}', " ")
}

fn snippet(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = flat.chars().take(200).collect();
    if flat.chars().count() > 200 {
        out.push('…');
    }
    out
}

fn summary(fetch: &Fetch, folder: &str, validity: u32, settings: &MailSettings) -> Option<Value> {
    let uid = fetch.uid?;
    let raw = fetch.body()?;
    let message = mail_parser::MessageParser::default().parse(raw)?;
    let unread = !fetch.flags().any(|f| f == Flag::Seen);
    Some(json!({
        "id": mail_id(folder, validity, uid),
        "messageId": message.message_id(),
        "from": address_list(message.from()),
        "to": address_list(message.to()),
        "subject": message.subject(),
        "date": message.date().map(|d| d.to_rfc3339()),
        "snippet": snippet(&text_of(&message)),
        "unread": unread,
        "webLink": settings.web_link(message.message_id(), message.subject()),
    }))
}

// ---- the client ----------------------------------------------------------------------

/// Runs the mailbox actions: the settings come from the vault for each call. A call may
/// change them (Microsoft's new refresh token): the caller keeps them back in the vault.
#[derive(Default)]
pub struct MailClient {
    pub microsoft: super::microsoft::MicrosoftAuth,
}

impl MailClient {
    pub fn new(microsoft: Option<super::microsoft::MicrosoftConfig>) -> Self {
        Self { microsoft: super::microsoft::MicrosoftAuth::new(microsoft) }
    }

    /// The settings to sign in with now: for Microsoft, an access token instead of the
    /// refresh token (and `settings` takes the new refresh token, if one came).
    async fn signed(&self, settings: &mut MailSettings) -> GResult<MailSettings> {
        if !settings.microsoft {
            return Ok(settings.clone());
        }
        let (token, renewed) = self.microsoft.access_token(&settings.password).await?;
        if let Some(renewed) = renewed {
            settings.password = renewed.to_string();
        }
        let mut signed = settings.clone();
        signed.password = token.to_string();
        signed.bearer = true;
        Ok(signed)
    }

    /// Signs in once to IMAP and to SMTP, to check the servers and the app password
    /// (when connecting): a mailbox that can read but not send is not connected.
    pub async fn check(&self, settings: &mut MailSettings) -> GResult<()> {
        let settings = &self.signed(settings).await?;
        let mut session = sign_in(settings).await?;
        let found = folders(&mut session).await;
        close(session).await;
        found?;
        let transport = smtp_transport(settings)?;
        match tokio::time::timeout(CONNECT_TIMEOUT + COMMAND_TIMEOUT, transport.test_connection()).await {
            Err(_) => Err(unreachable(&settings.smtp, "no answer")),
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(unreachable(&settings.smtp, "the connection closed")),
            Ok(Err(e)) => Err(smtp_error(&settings.smtp, e)),
        }
    }

    /// New e-mails in the inbox since `cursor` ("UIDVALIDITY:UIDNEXT"), oldest first, at
    /// most `MAX_NEW`: when more arrived, the cursor stops after the last one returned and
    /// the next check goes on from there, so none is skipped. Without a cursor, or if the
    /// inbox was rebuilt, it only says where the inbox is now: nothing already there is
    /// reported.
    pub async fn poll_new(&self, settings: &mut MailSettings, cursor: Option<&str>) -> GResult<(String, Vec<Value>)> {
        const MAX_NEW: usize = 50;
        let settings = &self.signed(settings).await?;
        let mut session = sign_in(settings).await?;
        let result = async {
            let mailbox = timed(session.examine("INBOX")).await?;
            let validity = mailbox.uid_validity.filter(|v| *v != 0).ok_or_else(|| ServiceError::Failed("this mailbox gives its e-mails no lasting ids (no UIDVALIDITY)".into()))?;
            let next = mailbox.uid_next.unwrap_or(1);
            let now = format!("{validity}:{next}");
            let from = cursor.and_then(|c| c.split_once(':')).and_then(|(v, n)| Some((v.parse::<u32>().ok()?, n.parse::<u32>().ok()?)));
            let Some((_, from)) = from.filter(|(v, from)| *v == validity && *from < next) else { return Ok((now, vec![])) };
            // "from:*" also returns the last e-mail when none is newer: keep only new UIDs.
            let mut uids: Vec<u32> = uid_search(&mut session, &[atom("UID"), atom(format!("{from}:*"))]).await?.into_iter().filter(|u| *u >= from).collect();
            uids.sort_unstable();
            let more = uids.len() > MAX_NEW;
            let uids = &uids[..uids.len().min(MAX_NEW)];
            let Some(last) = uids.last() else { return Ok((now, vec![])) };
            // More than fit in one check: the next one starts right after this batch.
            let now = if more { format!("{validity}:{}", last + 1) } else { now };
            let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
            let query = format!("(UID FLAGS BODY.PEEK[]<0.{SEARCH_BYTES}>)");
            let fetches: Vec<Fetch> = timed(async { session.uid_fetch(&set, &query).await?.try_collect::<Vec<_>>().await }).await?;
            let mut found: Vec<(u32, Value)> = fetches.iter().filter_map(|f| Some((f.uid?, summary(f, "INBOX", validity, settings)?))).collect();
            found.sort_by_key(|(uid, _)| *uid);
            Ok((now, found.into_iter().map(|(_, v)| v).collect()))
        }
        .await;
        close(session).await;
        result
    }

    pub async fn run(&self, settings: &mut MailSettings, action: &str, input: &Value) -> GResult<Value> {
        // Computed from the settings: no sign-in (nor Microsoft token) needed.
        if action == "mail_links" {
            return links(settings, input);
        }
        let settings = &self.signed(settings).await?;
        match action {
            "mail_search" => self.search(settings, input).await,
            "mail_read" => self.read(settings, input).await,
            "mail_draft" => self.compose(settings, input, false).await,
            "mail_send" => self.compose(settings, input, true).await,
            other => Err(ServiceError::Failed(format!("unknown action {other}"))),
        }
    }

    async fn search(&self, settings: &MailSettings, input: &Value) -> GResult<Value> {
        let mut session = sign_in(settings).await?;
        let result = search_in(&mut session, input, settings).await;
        close(session).await;
        result
    }

    async fn read(&self, settings: &MailSettings, input: &Value) -> GResult<Value> {
        let mail = parse_id(required(input, "id")?)?;
        let mut session = sign_in(settings).await?;
        let result = fetch_one(&mut session, &mail, &format!("(UID FLAGS BODY.PEEK[]<0.{READ_BYTES}>)")).await;
        close(session).await;
        let raw = result?;
        let message = mail_parser::MessageParser::default().parse(&raw).ok_or_else(|| ServiceError::Failed("this e-mail could not be read".into()))?;
        let attachments: Vec<String> = message.attachments().filter_map(|a| a.attachment_name().map(str::to_string)).collect();
        Ok(json!({
            "id": mail_id(&mail.folder, mail.validity, mail.uid),
            "messageId": message.message_id(),
            "from": address_list(message.from()),
            "to": address_list(message.to()),
            "cc": address_list(message.cc()),
            "subject": message.subject(),
            "date": message.date().map(|d| d.to_rfc3339()),
            "text": cut(text_of(&message).trim().to_string(), MAX_MAIL_CHARS),
            "attachments": attachments,
            "webLink": settings.web_link(message.message_id(), message.subject()),
        }))
    }

    async fn compose(&self, settings: &MailSettings, input: &Value, send: bool) -> GResult<Value> {
        let to = addresses(input, "to")?.ok_or_else(|| ServiceError::Failed("missing `to` in the input".into()))?;
        let cc = addresses(input, "cc")?;
        let mut subject = str_input(input, "subject").unwrap_or_default().to_string();
        let body = input.get("body").and_then(Value::as_str).unwrap_or_default();
        let mut session = sign_in(settings).await?;
        let result = async {
            let mut reply_headers = String::new();
            if let Some(original) = str_input(input, "replyTo") {
                let raw = fetch_one(&mut session, &parse_id(original)?, "(UID BODY.PEEK[HEADER])").await?;
                let message = mail_parser::MessageParser::default().parse_headers(&raw).ok_or_else(|| ServiceError::Failed("the e-mail answered could not be read".into()))?;
                if let Some(id) = message.message_id().filter(|id| !id.contains(['\r', '\n', '<', '>'])) {
                    let id = format!("<{id}>");
                    let earlier: Vec<String> = message.references().map(|list| list.iter().map(|r| format!("<{r}>")).collect()).unwrap_or_default();
                    let earlier: Vec<String> = earlier.into_iter().filter(|r| !r.contains(['\r', '\n'])).collect();
                    let references = if earlier.is_empty() { id.clone() } else { format!("{} {id}", earlier.join(" ")) };
                    reply_headers = format!("In-Reply-To: {id}\r\nReferences: {references}\r\n");
                }
                if subject.is_empty() {
                    let original_subject = message.subject().unwrap_or_default().to_string();
                    subject = if original_subject.to_lowercase().starts_with("re:") { original_subject } else { format!("Re: {original_subject}") };
                }
            }
            if subject.contains(['\r', '\n']) {
                return Err(ServiceError::Failed("the subject must fit on one line".into()));
            }
            let raw = rfc822(&settings.address, &to, cc.as_deref(), &subject, &reply_headers, body);
            let found = folders(&mut session).await?;
            if send {
                smtp_send(settings, &to, cc.as_deref(), &raw).await?;
                // Gmail files what SMTP sent by itself; other servers need a copy.
                if !is_gmail(&mut session).await.unwrap_or(false) {
                    if let Some(sent) = &found.sent {
                        let _ = timed(session.append(sent, Some("(\\Seen)"), None, raw.as_bytes())).await;
                    }
                }
                Ok(json!({ "sent": true }))
            } else {
                let drafts = found.drafts.ok_or_else(|| ServiceError::Failed("this mailbox has no drafts folder".into()))?;
                timed(session.append(&drafts, Some("(\\Draft \\Seen)"), None, raw.as_bytes())).await?;
                Ok(json!({ "draft": true, "folder": drafts }))
            }
        }
        .await;
        close(session).await;
        result
    }
}

async fn search_in(session: &mut Session, input: &Value, settings: &MailSettings) -> GResult<Value> {
    let gmail = is_gmail(session).await?;
    let found = folders(session).await?;
    // Gmail understands "in:sent" itself; elsewhere it means searching the sent folder.
    let sent = !gmail && str_input(input, "query").is_some_and(|q| terms(q).iter().any(|t| t.eq_ignore_ascii_case("in:sent")));
    let folder = match (sent, found.sent) {
        (true, Some(sent)) => sent,
        (true, None) => return Err(ServiceError::Failed("this mailbox has no sent folder".into())),
        (false, _) => found.search,
    };
    let mailbox = timed(session.examine(&folder)).await?;
    let validity = mailbox.uid_validity.filter(|v| *v != 0).ok_or_else(|| ServiceError::Failed("this mailbox gives its e-mails no lasting ids (no UIDVALIDITY)".into()))?;
    let mut uids = uid_search(session, &search_criteria(str_input(input, "query"), gmail)).await?;
    uids.sort_unstable_by_key(|uid| std::cmp::Reverse(*uid));
    uids.truncate(max_input(input, 20, 50) as usize);
    if uids.is_empty() {
        return Ok(json!([]));
    }
    let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let query = format!("(UID FLAGS BODY.PEEK[]<0.{SEARCH_BYTES}>)");
    let fetches: Vec<Fetch> = timed(async { session.uid_fetch(&set, &query).await?.try_collect::<Vec<_>>().await }).await?;
    let mut found: Vec<(u32, Value)> = fetches.iter().filter_map(|f| Some((f.uid?, summary(f, &folder, validity, settings)?))).collect();
    found.sort_by_key(|(uid, _)| std::cmp::Reverse(*uid));
    Ok(Value::Array(found.into_iter().map(|(_, v)| v).collect()))
}

/// One e-mail, by its id (refused if its folder was rebuilt since: UIDs changed).
async fn fetch_one(session: &mut Session, mail: &MailRef, query: &str) -> GResult<Vec<u8>> {
    let mailbox = timed(session.examine(&mail.folder)).await.map_err(|_| ServiceError::Failed("this e-mail id is no longer valid: search again".into()))?;
    if mailbox.uid_validity != Some(mail.validity) {
        return Err(ServiceError::Failed("this e-mail id is no longer valid: search again".into()));
    }
    let uid = mail.uid;
    let fetches: Vec<Fetch> = timed(async { session.uid_fetch(uid.to_string(), query).await?.try_collect::<Vec<_>>().await }).await?;
    let fetch = fetches.into_iter().find(|f| f.uid == Some(uid)).ok_or_else(|| ServiceError::Failed("no such e-mail (deleted or moved?)".into()))?;
    fetch.body().or(fetch.header()).map(<[u8]>::to_vec).ok_or_else(|| ServiceError::Failed("the server sent no content".into()))
}

/// A plain-text e-mail (headers checked by the callers: no CR or LF can get in).
fn rfc822(from: &str, to: &str, cc: Option<&str>, subject: &str, reply_headers: &str, body: &str) -> String {
    let domain = from.rsplit('@').next().unwrap_or("beseem.local");
    let mut raw = format!(
        "From: {from}\r\nTo: {to}\r\n{}Subject: {}\r\nDate: {}\r\nMessage-ID: <{}@{domain}>\r\n{reply_headers}MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n",
        cc.map(|cc| format!("Cc: {cc}\r\n")).unwrap_or_default(),
        encode_header(subject),
        chrono::Local::now().to_rfc2822(),
        uuid::Uuid::new_v4().simple(),
    );
    let encoded = base64::engine::general_purpose::STANDARD.encode(body.replace("\r\n", "\n").replace('\n', "\r\n"));
    for line in encoded.as_bytes().chunks(76) {
        raw.push_str(std::str::from_utf8(line).unwrap_or_default());
        raw.push_str("\r\n");
    }
    raw
}

type Smtp = lettre::AsyncSmtpTransport<lettre::Tokio1Executor>;

fn smtp_error(server: &Server, error: lettre::transport::smtp::Error) -> ServiceError {
    match error.status().map(|code| code.to_string()) {
        Some(code) if code == "535" || code == "534" => refused(),
        _ => ServiceError::Failed(format!("The mail server {} refused: {error}", server.host)),
    }
}

fn smtp_transport(settings: &MailSettings) -> GResult<Smtp> {
    use lettre::transport::smtp::authentication::Credentials;
    use lettre::transport::smtp::client::{Tls, TlsParameters};
    let server = &settings.smtp;
    if server.security == Security::Plain && !is_loopback(&server.host) {
        return Err(ServiceError::Failed("an unencrypted connection is only allowed to this machine".into()));
    }
    let parameters = || TlsParameters::new_rustls(server.host.clone()).map_err(|e| unreachable(server, e));
    let tls = match server.security {
        Security::Tls => Tls::Wrapper(parameters()?),
        Security::Starttls => Tls::Required(parameters()?),
        Security::Plain => Tls::None,
    };
    let mut builder = Smtp::builder_dangerous(server.host.as_str())
        .port(server.port)
        .tls(tls)
        .timeout(Some(COMMAND_TIMEOUT))
        .credentials(Credentials::new(settings.address.clone(), settings.password.clone()));
    if settings.bearer {
        builder = builder.authentication(vec![lettre::transport::smtp::authentication::Mechanism::Xoauth2]);
    } else if server.security == Security::Plain {
        // lettre only offers a password over TLS unless told which mechanism to use.
        builder = builder.authentication(vec![lettre::transport::smtp::authentication::Mechanism::Plain]);
    }
    Ok(builder.build())
}

async fn smtp_send(settings: &MailSettings, to: &str, cc: Option<&str>, raw: &str) -> GResult<()> {
    use lettre::AsyncTransport;
    let transport = smtp_transport(settings)?;
    let parse = |a: &str| a.trim().parse::<lettre::Address>().map_err(|_| ServiceError::Failed(format!("not an e-mail address: {a}")));
    let recipients = to.split(", ").chain(cc.into_iter().flat_map(|c| c.split(", "))).map(parse).collect::<GResult<Vec<_>>>()?;
    let envelope = lettre::address::Envelope::new(Some(parse(&settings.address)?), recipients).map_err(|e| ServiceError::Failed(e.to_string()))?;
    // lettre's own timeout covers the connection only: one deadline for the whole sending.
    match tokio::time::timeout(CONNECT_TIMEOUT + COMMAND_TIMEOUT, transport.send_raw(&envelope, raw.as_bytes())).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(smtp_error(&settings.smtp, e)),
        Err(_) => Err(ServiceError::Failed(
            "The mail server stopped answering while sending: the e-mail may or may not have left. Check the sent folder before sending it again.".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_providers_and_hosts() {
        let gmail = settings_for(&MailInput { address: " Anne@Gmail.com ".into(), password: "abcd efgh ijkl mnop".into(), ..Default::default() }).unwrap();
        assert_eq!((gmail.address.as_str(), gmail.password.as_str()), ("anne@gmail.com", "abcdefghijklmnop"));
        assert_eq!((gmail.imap.host.as_str(), gmail.smtp.port, gmail.smtp.security), ("imap.gmail.com", 465, Security::Tls));
        let icloud = settings_for(&MailInput { address: "a@icloud.com".into(), password: "x".into(), ..Default::default() }).unwrap();
        assert_eq!((icloud.smtp.port, icloud.smtp.security), (587, Security::Starttls));
        let code = |input: MailInput| settings_for(&input).unwrap_err().to_string();
        assert_eq!(code(MailInput { address: "a@entreprise.fr".into(), password: "x".into(), ..Default::default() }), "mail_hosts_needed");
        assert_eq!(code(MailInput { address: "a@outlook.fr".into(), password: "x".into(), ..Default::default() }), "mail_microsoft_unsupported");
        assert_eq!(code(MailInput { address: "pas une adresse".into(), password: "x".into(), ..Default::default() }), "mail_invalid_address");
        assert_eq!(code(MailInput { address: "a@b.fr".into(), password: " ".into(), ..Default::default() }), "mail_password_required");
        let bad_host = MailInput { address: "a@b.fr".into(), password: "x".into(), imap_host: Some("imap.b.fr\r\nX".into()), smtp_host: Some("smtp.b.fr".into()), ..Default::default() };
        assert_eq!(code(bad_host), "mail_invalid_host");
        // A Google Workspace address: Google's servers, typed by the user.
        let workspace = settings_for(&MailInput {
            address: "compta@entreprise.fr".into(),
            password: "x".into(),
            imap_host: Some("imap.gmail.com".into()),
            smtp_host: Some("smtp.gmail.com".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!((workspace.imap.port, workspace.smtp.port), (993, 465));
        // Plain text only to this machine.
        let local = settings_for(&MailInput { address: "a@b.fr".into(), password: "x".into(), imap_host: Some("127.0.0.1".into()), imap_port: Some(1143), smtp_host: Some("127.0.0.1".into()), smtp_port: Some(1025) }).unwrap();
        assert_eq!((local.imap.security, local.smtp.security), (Security::Plain, Security::Plain));
        let remote = settings_for(&MailInput { address: "a@b.fr".into(), password: "x".into(), imap_host: Some("imap.b.fr".into()), imap_port: Some(1143), smtp_host: Some("smtp.b.fr".into()), smtp_port: Some(1025) }).unwrap();
        assert_eq!((remote.imap.security, remote.smtp.security), (Security::Tls, Security::Tls));
        // The port typed with the host (STARTTLS on 587).
        let typed = settings_for(&MailInput { address: "a@b.fr".into(), password: "x".into(), imap_host: Some("imap.b.fr".into()), smtp_host: Some("smtp.b.fr:587".into()), ..Default::default() }).unwrap();
        assert_eq!((typed.smtp.host.as_str(), typed.smtp.port, typed.smtp.security), ("smtp.b.fr", 587, Security::Starttls));
        let bad_port = MailInput { address: "a@b.fr".into(), password: "x".into(), imap_host: Some("imap.b.fr:abc".into()), smtp_host: Some("smtp.b.fr".into()), ..Default::default() };
        assert_eq!(code(bad_port), "mail_invalid_host");
        assert!(is_temporary("code: Some(Unavailable), info: Some(\"[UNAVAILABLE] try later\")") && !is_temporary("code: Some(AuthenticationFailed), info: None"));
    }

    #[test]
    fn gmail_queries_become_imap_criteria() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let command = |query: &str| search_command(&imap_criteria(query, today));
        assert_eq!(command(""), ["UID SEARCH ALL"]);
        assert_eq!(command("from:anne is:unread newer_than:7d"), ["UID SEARCH FROM \"anne\" UNSEEN SINCE 30-Nov-2026"]);
        assert_eq!(command("subject:\"Facture F-118\" has:attachment after:2026/11/01"), ["UID SEARCH SUBJECT \"Facture F-118\" SINCE 1-Nov-2026"]);
        // Accents go as literals (byte size, then the bytes once the server says go on).
        assert_eq!(command("subject:réunion paul"), ["UID SEARCH CHARSET UTF-8 SUBJECT {8}", "réunion TEXT \"paul\""]);
        // Durations a person (or an AI) might mistype never panic.
        assert_eq!(command("newer_than:7é older_than:99999999999d newer_than:d"), ["UID SEARCH ALL"]);
        let gmail = |query: Option<&str>| search_command(&search_criteria(query, true));
        assert_eq!(gmail(Some("from:anne has:attachment")), ["UID SEARCH X-GM-RAW \"from:anne has:attachment\""]);
        assert_eq!(gmail(Some("a\r\nb\" \\X")), ["UID SEARCH X-GM-RAW \"a  b\\\" \\\\X\""]);
        assert_eq!(gmail(Some("réunion")), ["UID SEARCH CHARSET UTF-8 X-GM-RAW {8}", "réunion"]);
        assert_eq!(gmail(None), ["UID SEARCH ALL"]);
    }

    #[test]
    fn ids_and_the_message_written() {
        let id = mail_id("[Gmail]/Tous les messages", 7, 42);
        assert_eq!(parse_id(&id).unwrap(), MailRef { folder: "[Gmail]/Tous les messages".into(), validity: 7, uid: 42 });
        assert!(parse_id("42").is_err() && parse_id("a.b").is_err() && parse_id("7.42").is_err());
        assert!(parse_id(&mail_id("INBOX", 0, 42)).is_err(), "no UIDVALIDITY, no lasting id");
        assert!(parse_id(&mail_id("a\r\nb", 7, 42)).is_err());
        let raw = rfc822("moi@b.fr", "anne@x.fr", Some("c@y.fr"), "Réglé", "In-Reply-To: <m1@x>\r\nReferences: <m1@x>\r\n", "Bonjour\nMerci");
        assert!(raw.starts_with("From: moi@b.fr\r\nTo: anne@x.fr\r\nCc: c@y.fr\r\nSubject: =?UTF-8?B?UsOpZ2zDqQ==?=\r\n"), "{raw}");
        assert!(raw.contains("In-Reply-To: <m1@x>\r\n") && raw.contains("@b.fr>\r\n"));
        let parsed = mail_parser::MessageParser::default().parse(raw.as_bytes()).unwrap();
        assert_eq!((parsed.subject(), parsed.body_text(0).as_deref()), (Some("Réglé"), Some("Bonjour\r\nMerci")));
    }

    fn mailbox(address: &str, imap_host: Option<&str>) -> MailSettings {
        let hosts = imap_host.map(|h| (Some(h.to_string()), Some(format!("smtp.{h}"))));
        let (imap_host, smtp_host) = hosts.unwrap_or_default();
        settings_for(&MailInput { address: address.into(), password: "x".into(), imap_host, smtp_host, ..Default::default() }).unwrap()
    }

    #[test]
    fn links_to_the_webmail() {
        // Gmail over IMAP: a search on the Message-ID, in the right account.
        let gmail = mailbox("anne+pro@gmail.com", None);
        assert_eq!(gmail.webmail(), Webmail::Gmail);
        assert_eq!(
            gmail.web_link(Some("<CAB+x=1@mail.gmail.com>"), Some("Facture")).as_deref(),
            Some("https://mail.google.com/mail/u/?authuser=anne%2Bpro%40gmail.com#search/rfc822msgid:CAB%2Bx%3D1%40mail.gmail.com")
        );
        assert_eq!(gmail.web_link(None, Some("Facture")), None, "no Message-ID, no link");
        // Google Workspace: Google's servers typed by the user.
        assert_eq!(mailbox("compta@entreprise.fr", Some("imap.gmail.com")).webmail(), Webmail::Gmail);
        // Yahoo: a search on the subject.
        let yahoo = mailbox("a@yahoo.fr", None);
        assert_eq!(yahoo.web_link(Some("m1@yahoo.com"), Some("Réunion lundi")).as_deref(), Some("https://mail.yahoo.com/d/search/keyword=R%C3%A9union%20lundi"));
        // Outlook (signed in with Microsoft), iCloud, any other: none, the e-mail is read in Beseem.
        let outlook = MailSettings::microsoft("a@outlook.fr".into(), "token", (tls("outlook.office365.com", 993), tls("smtp-mail.outlook.com", 587)));
        assert_eq!(outlook.web_link(Some("m1@x"), Some("Hello")), None);
        assert_eq!(mailbox("a@icloud.com", None).web_link(Some("m1@x"), Some("Hello")), None);
        assert_eq!(mailbox("a@free.fr", None).webmail(), Webmail::None);
        // mail_links: the same, for e-mails already recorded.
        let found = links(&gmail, &json!({ "mails": [{ "id": "SU5CT1g.7.42", "messageId": "m1@x.fr" }, { "id": "b" }] })).unwrap();
        assert_eq!(found, json!([
            { "id": "SU5CT1g.7.42", "webLink": "https://mail.google.com/mail/u/?authuser=anne%2Bpro%40gmail.com#search/rfc822msgid:m1%40x.fr" },
            { "id": "b", "webLink": null },
        ]));
        assert!(links(&gmail, &json!({})).is_err());
    }
}
