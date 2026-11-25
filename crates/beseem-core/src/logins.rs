//! Logins to websites ("Connexions" in the app). The AI, views and the web app only ever
//! see these records: the secrets themselves (username, password, one-time-code key,
//! session) live in the server's vault and never travel in events, projections, prompts
//! or tool results.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How many logins one AI turn may ask for.
pub const MAX_LOGIN_REQUESTS_PER_RUN: usize = 3;
pub const MAX_LOGIN_LABEL_CHARS: usize = 80;
pub const MAX_LOGIN_REASON_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SiteLoginStatus {
    /// Asked for by the AI; the user has not filled it in yet.
    Requested,
    Ready,
    /// The site refused it, or its secrets can no longer be read: the user should update it.
    NeedsAttention,
    /// The user said no to the request.
    Declined,
}

/// Which secrets the vault holds for a login (never their values).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SiteLoginSecrets {
    pub username: bool,
    pub password: bool,
    /// Key of the one-time codes (two-step verification).
    pub totp: bool,
    /// Cookies of a session kept after a login.
    pub session: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SiteLogin {
    pub id: String,
    pub label: String,
    /// The site, as a host name ("portail.exemple.fr"). Its subdomains match too; no
    /// other site ever gets this login.
    pub domain: String,
    pub workspace_ids: Vec<String>,
    pub status: SiteLoginStatus,
    /// Why the AI asked for it, shown on the request card. Empty when the user added it.
    pub reason: String,
    pub secrets: SiteLoginSecrets,
    /// The view whose conversation asked for it.
    pub requested_by_view: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// The host name of a site typed by a person or the AI: "https://www.Exemple.fr/login"
/// gives "exemple.fr". None when it is not a site.
pub fn normalize_domain(input: &str) -> Option<String> {
    let mut rest = input.trim();
    if let Some(i) = rest.find("://") {
        rest = &rest[i + 3..];
    }
    let rest = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let rest = rest.rsplit('@').next().unwrap_or_default(); // user:pass@host
    let host = rest.split(':').next().unwrap_or_default().trim_end_matches('.').to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let valid_label = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let labels: Vec<&str> = host.split('.').collect();
    let ok = host.len() <= 253 && labels.iter().all(|l| valid_label(l)) && (labels.len() >= 2 || host == "localhost");
    ok.then_some(host)
}

/// Whether a page's host belongs to the login's site (the site itself or a subdomain).
pub fn domain_matches(domain: &str, host: &str) -> bool {
    let host = host.trim_end_matches('.').to_lowercase();
    host == domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_are_reduced_to_their_host() {
        assert_eq!(normalize_domain("https://www.Exemple.fr/login?x=1").as_deref(), Some("exemple.fr"));
        assert_eq!(normalize_domain("portail.rh.exemple.fr").as_deref(), Some("portail.rh.exemple.fr"));
        assert_eq!(normalize_domain("http://user:pw@intranet.local:8443/").as_deref(), Some("intranet.local"));
        assert_eq!(normalize_domain("localhost:3000").as_deref(), Some("localhost"));
        assert_eq!(normalize_domain("not a site"), None);
        assert_eq!(normalize_domain("exemple"), None);
        assert_eq!(normalize_domain(""), None);
    }

    #[test]
    fn a_login_only_matches_its_site() {
        assert!(domain_matches("exemple.fr", "exemple.fr"));
        assert!(domain_matches("exemple.fr", "login.exemple.fr"));
        assert!(domain_matches("exemple.fr", "LOGIN.Exemple.FR."));
        assert!(!domain_matches("exemple.fr", "faux-exemple.fr"));
        assert!(!domain_matches("exemple.fr", "exemple.fr.evil.com"));
        assert!(!domain_matches("login.exemple.fr", "exemple.fr"));
    }
}
