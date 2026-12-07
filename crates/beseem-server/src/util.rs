use chrono::{SecondsFormat, Utc};
use rand::RngCore;

/// ISO-8601 timestamp with milliseconds (sorts lexicographically).
pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// 256-bit random token, URL-safe.
pub fn random_token() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Constant-time string comparison (tokens).
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Logs of libraries that write what goes over the wire at their debug or trace level:
/// an IMAP LOGIN or SMTP AUTH (a mailbox's password), a socket message (what the user
/// typed in a card). Kept at warn whatever RUST_LOG asks.
pub const WIRE_LOGS: [&str; 6] = ["async_imap", "imap_proto", "lettre", "tungstenite", "tokio_tungstenite", "axum::extract::ws"];

pub fn quiet_secrets(mut filter: tracing_subscriber::EnvFilter) -> tracing_subscriber::EnvFilter {
    for target in WIRE_LOGS {
        if let Ok(directive) = format!("{target}=warn").parse() {
            filter = filter.add_directive(directive);
        }
    }
    filter
}

#[cfg(test)]
mod wire_log_tests {
    #[test]
    fn wire_logs_stay_quiet_even_with_trace_asked() {
        let filter = super::quiet_secrets(tracing_subscriber::EnvFilter::new("trace")).to_string();
        for target in super::WIRE_LOGS {
            assert!(filter.contains(&format!("{target}=warn")), "{filter}");
        }
    }
}
