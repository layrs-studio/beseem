//! Logins to websites: the records everyone sees (events, the app, the AI's tools) and
//! the secrets only the vault keeps. The user types secrets in Beseem's own forms (the
//! Connections page, or the card shown in a conversation when the AI asks); they go
//! straight to the vault, never through the AI or the event log.

use crate::orchestrator::{Commit, Orchestrator};
use crate::util::now_iso;
use crate::vault::{SecretField, Vault};
use anyhow::{anyhow, bail, Result};
use beseem_core::decide::ReadModel;
use beseem_core::*;
use std::sync::Arc;

/// What the user filled in. `None` leaves a secret as it is; an empty string removes it.
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginInput {
    pub login_id: Option<String>,
    pub label: String,
    pub domain: String,
    pub workspace_ids: Vec<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub totp: Option<String>,
}

pub struct LoginService {
    orch: Arc<Orchestrator>,
    vault: Option<Vault>,
}

/// The key of one-time codes, as typed or pasted: the base32 key itself, or the
/// `otpauth://` link of a QR code. Returns the key, normalized.
pub fn parse_totp(input: &str) -> Option<String> {
    let input = input.trim();
    let key = if input.to_lowercase().starts_with("otpauth://") {
        let query = input.split_once('?')?.1;
        query.split('&').find_map(|p| p.strip_prefix("secret="))?.to_string()
    } else {
        input.to_string()
    };
    let key: String = key.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_uppercase();
    let key = key.trim_end_matches('=').to_string();
    let valid = key.len() >= 16 && key.chars().all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c));
    valid.then_some(key)
}

impl LoginService {
    pub fn new(orch: Arc<Orchestrator>, vault: Vault) -> Self {
        Self { orch, vault: Some(vault) }
    }

    /// Records only, without the vault: what an AI tool may touch (asking for a login).
    pub fn new_view(orch: Arc<Orchestrator>) -> Self {
        Self { orch, vault: None }
    }

    pub fn vault(&self) -> Result<&Vault> {
        self.vault.as_ref().ok_or_else(|| anyhow!("no vault here"))
    }

    pub fn login(&self, id: &str) -> Option<SiteLogin> {
        self.orch.read(|s| s.login(id))
    }

    /// The logins a workspace may use.
    pub fn for_workspace(&self, workspace_id: &str) -> Vec<SiteLogin> {
        self.orch.read(|s| s.logins()).into_iter().filter(|l| l.workspace_ids.iter().any(|w| w == workspace_id)).collect()
    }

    /// The AI asks for a login during a turn: a card appears in the conversation. No
    /// duplicate: a site the workspace already has (connected, or a card still waiting) is
    /// returned as it is, and a site the user declined in this view is not asked again
    /// (the user can still fill in the old card, or use the Connections page).
    /// `another`: one more account on a site the workspace already has (a card still
    /// waiting for this site is returned instead of a second one).
    /// Returns the login, and whether a new card was posted.
    pub fn request(&self, run_id: &str, domain: &str, label: &str, reason: &str, another: bool) -> Result<(SiteLogin, bool)> {
        let domain = normalize_domain(domain).ok_or_else(|| anyhow!("`{domain}` is not a website address."))?;
        let mut result = None;
        self.orch.commit(|store| {
            let run = store.run(run_id).filter(|r| r.status == RunStatus::Running).ok_or_else(|| anyhow!("This run is no longer active."))?;
            let view = store.view(&run.view_id).ok_or_else(|| anyhow!("The view no longer exists."))?;
            let of_site: Vec<SiteLogin> = store.logins().into_iter().filter(|l| l.domain == domain && l.workspace_ids.contains(&view.workspace_id)).collect();
            if another {
                if let Some(waiting) = of_site.iter().find(|l| l.status == SiteLoginStatus::Requested) {
                    result = Some((waiting.clone(), false));
                    return Ok(None);
                }
            }
            // Another account: a new login, whatever the site already has.
            let existing = if another { None } else { of_site.iter().find(|l| l.status == SiteLoginStatus::Ready).or(of_site.first()).cloned() };
            let declined_elsewhere = existing
                .as_ref()
                .is_some_and(|l| l.status == SiteLoginStatus::Declined && l.requested_by_view.as_deref() != Some(view.id.as_str()));
            if let Some(login) = existing.as_ref().filter(|_| !declined_elsewhere) {
                result = Some((login.clone(), false));
                return Ok(None);
            }
            let now = now_iso();
            let label: String = label.trim().chars().take(MAX_LOGIN_LABEL_CHARS).collect();
            let login = SiteLogin {
                id: existing.as_ref().map(|l| l.id.clone()).unwrap_or_else(|| format!("login_{}", uuid::Uuid::new_v4().simple())),
                label: if label.is_empty() { domain.clone() } else { label },
                domain: domain.clone(),
                workspace_ids: existing.as_ref().map(|l| l.workspace_ids.clone()).unwrap_or_else(|| vec![view.workspace_id.clone()]),
                status: SiteLoginStatus::Requested,
                reason: reason.trim().chars().take(MAX_LOGIN_REASON_CHARS).collect(),
                secrets: existing.as_ref().map(|l| l.secrets).unwrap_or_default(),
                requested_by_view: Some(view.id.clone()),
                created_at: existing.as_ref().map(|l| l.created_at.clone()).unwrap_or_else(|| now.clone()),
                updated_at: now.clone(),
            };
            let item = Item {
                id: format!("{run_id}:login:{}", login.id),
                view_id: view.id.clone(),
                run_id: run_id.into(),
                kind: ItemKind::LoginRequest,
                text: String::new(),
                message: Some(Message::new("login.request").with("loginId", &login.id)),
                tool_name: None,
                tool_status: None,
                version: None,
                streaming: false,
                created_at: now.clone(),
                updated_at: now,
            };
            result = Some((login.clone(), true));
            Ok(Some(Commit::events(vec![DomainEvent::LoginUpserted { login }, DomainEvent::ItemUpserted { item }])))
        })?;
        result.ok_or_else(|| anyhow!("no login"))
    }

    /// Creates or updates a login with what the user typed.
    pub fn save(&self, input: LoginInput) -> Result<SiteLogin> {
        let vault = self.vault()?;
        let domain = normalize_domain(&input.domain).ok_or_else(|| anyhow!("invalid_domain"))?;
        let existing = input.login_id.as_deref().map(|id| self.login(id).ok_or_else(|| anyhow!("not_found"))).transpose()?;
        let workspaces = self.orch.read(|s| s.workspaces());
        let mut workspace_ids: Vec<String> = Vec::new();
        for id in input.workspace_ids {
            if !workspaces.iter().any(|w| w.id == id && w.archived_at.is_none()) {
                bail!("invalid_workspace");
            }
            if !workspace_ids.contains(&id) {
                workspace_ids.push(id);
            }
        }
        if workspace_ids.is_empty() {
            bail!("no_workspace");
        }
        let totp = match input.totp.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(parse_totp(raw).ok_or_else(|| anyhow!("invalid_totp"))?),
            other => other.map(|_| String::new()),
        };
        let id = existing.as_ref().map(|l| l.id.clone()).unwrap_or_else(|| format!("login_{}", uuid::Uuid::new_v4().simple()));

        // Secrets first: the record only states what the vault really holds.
        let fields = [(SecretField::Username, input.username), (SecretField::Password, input.password), (SecretField::Totp, totp)];
        for (field, value) in fields {
            match value {
                Some(v) if v.is_empty() => vault.remove(&id, field)?,
                Some(v) if v.len() > field.max_len() => bail!("too_long"),
                Some(v) => vault.set(&id, field, &v)?,
                None => {}
            }
        }
        // A session belongs to its site.
        if existing.as_ref().is_some_and(|l| l.domain != domain) {
            vault.remove(&id, SecretField::Session)?;
        }
        let secrets = vault.secrets(&id);
        if !secrets.password && !secrets.session {
            if existing.is_none() {
                vault.remove_login(&id)?;
            }
            bail!("password_required");
        }
        let now = now_iso();
        let label: String = input.label.trim().chars().take(MAX_LOGIN_LABEL_CHARS).collect();
        let login = SiteLogin {
            id,
            label: if label.is_empty() { domain.clone() } else { label },
            domain,
            workspace_ids,
            status: SiteLoginStatus::Ready,
            reason: existing.as_ref().map(|l| l.reason.clone()).unwrap_or_default(),
            secrets,
            requested_by_view: existing.as_ref().and_then(|l| l.requested_by_view.clone()),
            created_at: existing.as_ref().map(|l| l.created_at.clone()).unwrap_or_else(|| now.clone()),
            updated_at: now,
        };
        self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::LoginUpserted { login: login.clone() }]))))?;
        Ok(login)
    }

    /// Keeps the session (cookies) after a connector's run, so the next run skips the login.
    pub fn keep_session(&self, id: &str, cookies_json: &str) -> Result<()> {
        let vault = self.vault()?;
        vault.set(id, SecretField::Session, cookies_json)?;
        self.refresh(id, None)
    }

    /// The site refused the login: the user should check it.
    pub fn mark_attention(&self, id: &str) -> Result<()> {
        if let Some(vault) = &self.vault {
            vault.remove(id, SecretField::Session)?;
        }
        self.refresh(id, Some(SiteLoginStatus::NeedsAttention))
    }

    /// Publishes the record again when what the vault holds (or the status) changed.
    fn refresh(&self, id: &str, status: Option<SiteLoginStatus>) -> Result<()> {
        let Some(login) = self.login(id) else { return Ok(()) };
        let secrets = self.vault()?.secrets(id);
        let status = status.unwrap_or(login.status);
        if secrets == login.secrets && status == login.status {
            return Ok(());
        }
        let login = SiteLogin { secrets, status, updated_at: now_iso(), ..login };
        self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::LoginUpserted { login: login.clone() }]))))
    }

    /// The user says no to a request.
    pub fn decline(&self, id: &str) -> Result<SiteLogin> {
        let login = self.login(id).ok_or_else(|| anyhow!("not_found"))?;
        if login.status != SiteLoginStatus::Requested {
            bail!("not_requested");
        }
        let login = SiteLogin { status: SiteLoginStatus::Declined, updated_at: now_iso(), ..login };
        self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::LoginUpserted { login: login.clone() }]))))?;
        Ok(login)
    }

    /// Forgets a login and every secret of it.
    pub fn remove(&self, id: &str) -> Result<()> {
        if self.login(id).is_none() {
            bail!("not_found");
        }
        self.vault()?.remove_login(id)?;
        self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::LoginRemoved { login_id: id.into() }]))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_time_code_keys_are_read_from_text_or_qr_links() {
        assert_eq!(parse_totp("jbsw y3dp ehpk 3pxp").as_deref(), Some("JBSWY3DPEHPK3PXP"));
        assert_eq!(parse_totp("otpauth://totp/Portail:moi?secret=JBSWY3DPEHPK3PXP&issuer=Portail").as_deref(), Some("JBSWY3DPEHPK3PXP"));
        assert_eq!(parse_totp("123456"), None);
        assert_eq!(parse_totp("not a key at all!"), None);
    }
}
