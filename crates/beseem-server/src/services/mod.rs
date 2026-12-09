//! Built-in connectors to services with an API: Google, and mailboxes (IMAP and SMTP).

pub mod google;
pub mod mail;
pub mod clipboard;
pub mod microsoft;

use serde_json::Value;

/// Why a built-in connector's call failed.
#[derive(Debug)]
pub enum ServiceError {
    /// The token or password is refused for good: the user must connect again.
    Reconnect(String),
    Failed(String),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::Reconnect(m) | ServiceError::Failed(m) => f.write_str(m),
        }
    }
}

impl From<anyhow::Error> for ServiceError {
    fn from(error: anyhow::Error) -> Self {
        ServiceError::Failed(format!("{error:#}"))
    }
}

pub type GResult<T> = std::result::Result<T, ServiceError>;

pub(crate) fn str_input<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

pub(crate) fn required<'a>(input: &'a Value, key: &str) -> GResult<&'a str> {
    str_input(input, key).ok_or_else(|| ServiceError::Failed(format!("missing `{key}` in the input")))
}

pub(crate) fn max_input(input: &Value, default: u64, max: u64) -> u64 {
    input.get("max").and_then(Value::as_u64).unwrap_or(default).clamp(1, max)
}

pub(crate) fn cut(mut text: String, max: usize) -> String {
    if text.chars().count() > max {
        text = text.chars().take(max).collect::<String>() + "\n… (cut)";
    }
    text
}

pub(crate) fn html_entities(text: &str) -> String {
    text.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

pub(crate) fn html_to_text(html: &str) -> String {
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

/// Percent-encodes everything but RFC 3986's unreserved characters (for a URL's path,
/// query or fragment).
pub(crate) fn percent(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The e-mails asked for links (mail_links, gmail_links): `{mails: [{…}]}`, 100 at most.
pub(crate) fn link_requests(input: &Value) -> GResult<Vec<&serde_json::Map<String, Value>>> {
    let mails = input.get("mails").and_then(Value::as_array).ok_or_else(|| ServiceError::Failed("missing `mails` in the input".into()))?;
    if mails.len() > 100 {
        return Err(ServiceError::Failed("100 e-mails at most per call".into()));
    }
    Ok(mails.iter().filter_map(Value::as_object).collect())
}

pub(crate) fn encode_header(text: &str) -> String {
    use base64::Engine;
    if text.is_ascii() {
        text.to_string()
    } else {
        format!("=?UTF-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(text))
    }
}

pub(crate) fn is_address(text: &str) -> bool {
    let text = text.trim();
    !text.contains(['\r', '\n', ',', ';', '<', '>', ' ', '"']) && text.split('@').count() == 2 && text.split('@').all(|p| !p.is_empty())
}

/// Recipients, as a string ("a@x.fr, b@y.fr") or a list; nothing else can go in the header.
pub(crate) fn addresses(input: &Value, key: &str) -> GResult<Option<String>> {
    let list: Vec<String> = match input.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => text.split([',', ';']).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(),
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(|a| a.trim().to_string()).collect(),
        Some(_) => return Err(ServiceError::Failed(format!("`{key}` must be e-mail addresses"))),
    };
    if let Some(bad) = list.iter().find(|a| !is_address(a)) {
        return Err(ServiceError::Failed(format!("not an e-mail address: {}", bad.replace(['\r', '\n'], " "))));
    }
    Ok((!list.is_empty()).then(|| list.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mail_text_and_recipients() {
        assert_eq!(html_to_text("<style>p{}</style><p>Bonjour&nbsp;Anne</p><p>À <b>demain</b></p>"), "Bonjour Anne\nÀ demain");
        assert_eq!(addresses(&json!({ "to": "a@x.fr; b@y.fr" }), "to").unwrap().as_deref(), Some("a@x.fr, b@y.fr"));
        assert!(addresses(&json!({ "to": "a@x.fr\r\nBcc: evil@x.fr" }), "to").is_err());
        assert_eq!(encode_header("Facture réglée"), "=?UTF-8?B?RmFjdHVyZSByw6lnbMOpZQ==?=");
        assert_eq!(percent("a+b@x.fr <é>"), "a%2Bb%40x.fr%20%3C%C3%A9%3E");
    }
}
