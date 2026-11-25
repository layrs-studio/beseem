//! Environment of a provider process bound to one account. Accounts are isolated by
//! their config home (CLAUDE_CONFIG_DIR / CODEX_HOME), never by changing HOME (that
//! would hide the macOS keychain).

use beseem_core::{Account, ProviderKind};
use std::collections::HashMap;

/// Variables that would leak another session's identity or credentials.
const STRIPPED_PREFIXES: &[&str] = &["CLAUDE_CODE_", "CLAUDE_AGENT_SDK_", "ANTHROPIC_", "OPENAI_", "CODEX_"];
const STRIPPED_EXACT: &[&str] = &["CLAUDECODE", "ELECTRON_RUN_AS_NODE", "CLAUDE_CONFIG_DIR"];
/// Needed by Claude Code on Windows; kept.
const KEPT: &[&str] = &["CLAUDE_CODE_GIT_BASH_PATH"];

pub fn provider_env(account: &Account, base: impl IntoIterator<Item = (String, String)>) -> HashMap<String, String> {
    // A system account is the user's own login, wherever they configured it to live.
    let own_home = match (account.home_path.is_none(), account.provider) {
        (true, ProviderKind::Claude) => Some("CLAUDE_CONFIG_DIR"),
        (true, ProviderKind::Codex) => Some("CODEX_HOME"),
        _ => None,
    };
    let mut env: HashMap<String, String> = base
        .into_iter()
        .filter(|(key, _)| {
            let upper = key.to_uppercase();
            KEPT.contains(&upper.as_str())
                || own_home == Some(upper.as_str())
                || !(STRIPPED_EXACT.contains(&upper.as_str()) || STRIPPED_PREFIXES.iter().any(|p| upper.starts_with(p)))
        })
        .collect();
    if let Some(home) = &account.home_path {
        let key = match account.provider {
            ProviderKind::Claude => "CLAUDE_CONFIG_DIR",
            ProviderKind::Codex => "CODEX_HOME",
        };
        env.insert(key.into(), home.clone());
    }
    // Identifies Beseem to the provider, as the Agent SDK lets apps do.
    if account.provider == ProviderKind::Claude {
        env.insert("CLAUDE_AGENT_SDK_CLIENT_APP".into(), format!("beseem/{}", env!("CARGO_PKG_VERSION")));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use beseem_core::{AccountKind, AccountStatus};

    #[test]
    fn strips_foreign_credentials_and_sets_the_account_home() {
        let account = Account {
            id: "a".into(),
            provider: ProviderKind::Codex,
            kind: AccountKind::Managed,
            label: "x".into(),
            home_path: Some("/data/profiles/codex/a".into()),
            status: AccountStatus::Ready,
            status_detail: None,
            email: None,
            plan: None,
            cli_version: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let base = [("PATH", "/bin"), ("OPENAI_API_KEY", "sk"), ("CODEX_HOME", "/other"), ("ELECTRON_RUN_AS_NODE", "1")]
            .map(|(k, v)| (k.to_string(), v.to_string()));
        let env = provider_env(&account, base);
        assert_eq!(env.get("PATH").map(String::as_str), Some("/bin"));
        assert!(!env.contains_key("OPENAI_API_KEY"));
        assert!(!env.contains_key("ELECTRON_RUN_AS_NODE"));
        assert_eq!(env.get("CODEX_HOME").map(String::as_str), Some("/data/profiles/codex/a"));
    }
}
