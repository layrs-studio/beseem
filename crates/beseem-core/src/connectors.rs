//! Website connectors: scripts written by the AI that read (and, once approved, act on) a
//! website the user logs into, through Beseem's invisible browser. A run is plain code:
//! no AI call, the same steps every time.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorActionKind {
    /// Only reads: the page cannot send any form or data.
    Read,
    /// Changes something on the site: runs only once the user approved it.
    Write,
}

/// One action a connector's script declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectorAction {
    pub id: String,
    pub kind: ConnectorActionKind,
    pub label: String,
    pub description: String,
    /// Fingerprint of the action's code: an approval holds only for this exact code.
    pub source_hash: String,
}

/// What a script declares, read without running anything on a site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectorManifest {
    pub name: String,
    /// The page opened first on each run.
    pub start: String,
    /// Sites the page may reach (each with its subdomains).
    pub hosts: Vec<String>,
    pub has_login: bool,
    pub actions: Vec<ConnectorAction>,
    /// Events a website connector declares: a reading action Beseem runs on a schedule,
    /// whose new items (by `key`) are reported.
    #[serde(default)]
    pub events: Vec<ScriptEvent>,
}

/// An event of a website connector (e.g. `new_invoice`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScriptEvent {
    pub id: String,
    pub label: String,
    /// The reading action run to check it; it returns a list of items.
    pub action: String,
    /// The item field that tells items apart (an invoice number…).
    pub key: String,
    pub every_minutes: u32,
}

/// Shortest interval between two checks of a website connector's event.
pub const MIN_SCRIPT_EVENT_MINUTES: u32 = 15;

/// Browser errors that mean the site could not be reached (down, no internet): changing
/// the script cannot help.
const UNREACHABLE: &[&str] = &[
    "net::ERR_NAME_NOT_RESOLVED",
    "net::ERR_CONNECTION_",
    "net::ERR_TIMED_OUT",
    "net::ERR_INTERNET_DISCONNECTED",
    "net::ERR_ADDRESS_UNREACHABLE",
    "net::ERR_NETWORK_CHANGED",
    "net::ERR_PROXY_CONNECTION_FAILED",
];

pub fn is_site_unreachable(error: &str) -> bool {
    UNREACHABLE.iter().any(|pattern| error.contains(pattern))
}

pub const MAX_CONNECTOR_SCRIPT_BYTES: usize = 200_000;
pub const MAX_CONNECTOR_OUTPUT_BYTES: usize = 1_000_000;

/// Reads per day and per action, then writes: a runaway view or task stops there.
pub const MAX_CONNECTOR_READS_PER_DAY: usize = 500;
pub const MAX_CONNECTOR_WRITES_PER_DAY: usize = 50;

/// A writing action the user allowed, for one exact version of its code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ApprovedWrite {
    pub action_id: String,
    pub source_hash: String,
}

/// A website connector of a workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Connector {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    /// The login it types (its site is always allowed).
    pub login_id: Option<String>,
    /// Current version of the script.
    pub version: u32,
    pub manifest: ConnectorManifest,
    /// Other sites the user allowed the page to reach.
    pub approved_hosts: Vec<String>,
    pub approved_writes: Vec<ApprovedWrite>,
    /// Stopped by the user: nothing runs.
    pub paused: bool,
    pub last_run_at: Option<String>,
    /// Why the last run failed, if it did.
    pub last_error: Option<String>,
    /// The view whose AI first wrote it: where a repair asked from the Connections page runs.
    #[serde(default)]
    pub origin_view_id: Option<String>,
    /// The AI turn repairing it (or that last did).
    #[serde(default)]
    pub repair_run_id: Option<String>,
    /// An automatic repair was already tried since the last run that worked: the next
    /// failure waits for the user instead of starting another one.
    #[serde(default)]
    pub auto_repair_spent: bool,
    /// Built-in connectors (Google…): the service account. None for a website script.
    #[serde(default)]
    pub service: Option<crate::services::ConnectedService>,
    /// Writing actions the user wants to confirm at every call (a card outside the canvas).
    #[serde(default)]
    pub confirm_each: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Connector {
    /// Sites of the script the user has not allowed yet (the login's site needs no approval).
    pub fn pending_hosts(&self, login_domain: Option<&str>) -> Vec<String> {
        self.manifest
            .hosts
            .iter()
            .filter(|h| !login_domain.is_some_and(|d| crate::logins::domain_matches(d, h)))
            .filter(|h| !self.approved_hosts.contains(h))
            .cloned()
            .collect()
    }

    /// Writing actions whose current code the user has not approved.
    pub fn pending_writes(&self) -> Vec<&ConnectorAction> {
        self.manifest.actions.iter().filter(|a| !self.allowed(a)).collect()
    }

    /// A reading action always runs; a writing one once the user approved its current code.
    pub fn allowed(&self, action: &ConnectorAction) -> bool {
        action.kind == ConnectorActionKind::Read
            || self.approved_writes.iter().any(|w| w.action_id == action.id && w.source_hash == action.source_hash)
    }
}

/// Most connections a view may list in its "only these" setting.
pub const MAX_VIEW_CONNECTIONS: usize = 200;

/// Which connections of its workspace a view (its AI, its tasks, its canvas) may use.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(tag = "mode", rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorAccess {
    /// Every connection of the workspace, those added later too.
    #[default]
    All,
    /// Only these connections (by id).
    #[serde(rename_all = "camelCase")]
    Only { connector_ids: Vec<String> },
}

impl ConnectorAccess {
    pub fn allows(&self, connector_id: &str) -> bool {
        match self {
            ConnectorAccess::All => true,
            ConnectorAccess::Only { connector_ids } => connector_ids.iter().any(|id| id == connector_id),
        }
    }

    /// The same access with one more connection (nothing changes in "all" mode).
    pub fn with(&self, connector_id: &str) -> Option<ConnectorAccess> {
        match self {
            ConnectorAccess::Only { connector_ids } if !connector_ids.iter().any(|id| id == connector_id) && connector_ids.len() < MAX_VIEW_CONNECTIONS => {
                let mut connector_ids = connector_ids.clone();
                connector_ids.push(connector_id.into());
                Some(ConnectorAccess::Only { connector_ids })
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorRunStatus {
    Completed,
    Failed,
    /// Not run: paused, not approved, or over the daily limit.
    Refused,
}

/// One line of a connector's journal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectorRun {
    pub id: String,
    pub connector_id: String,
    pub action_id: String,
    pub kind: ConnectorActionKind,
    pub version: u32,
    pub status: ConnectorRunStatus,
    /// Who asked: "view:<id>", "ai:<run id>" or "user".
    pub caller: String,
    /// For writing actions: what was sent, and the result (kept to answer a repeated call).
    #[ts(type = "unknown")]
    pub input: Option<serde_json::Value>,
    #[ts(type = "unknown")]
    pub output: Option<serde_json::Value>,
    pub idempotency_key: Option<String>,
    pub error: Option<String>,
    pub started_at: String,
    pub finished_at: String,
}

/// Events built-in connectors can report, and the product each one needs.
pub const CONNECTOR_EVENTS: &[(&str, &str)] = &[
    ("mail.new", crate::services::MAIL_PRODUCT),
    ("calendar.changed", "calendar"),
    ("drive.changed", "drive"),
];

impl Connector {
    /// The events this connector can report: its connected products' for a built-in
    /// connector, the ones its script declares for a website.
    pub fn events(&self) -> Vec<&str> {
        match &self.service {
            Some(service) => CONNECTOR_EVENTS
                .iter()
                .filter(|(_, product)| service.products.iter().any(|p| p == product))
                .map(|(kind, _)| *kind)
                .collect(),
            None => self.manifest.events.iter().map(|e| e.id.as_str()).collect(),
        }
    }
}

impl Connector {
    /// Connected: not paused by the user, and its service account (if any) needs no new sign-in.
    pub fn is_connected(&self) -> bool {
        !self.paused && !self.service.as_ref().is_some_and(|s| s.needs_reconnect)
    }
}

/// Whether a connection brings real data to a view: the view may use it, it is connected
/// and, when the view's tasks listen to connector events (`mail.new`…), it reports one of
/// them. A view without such tasks is fed by any connection it may use.
pub fn feeds_view(view: &crate::entities::View, connector: &Connector) -> bool {
    use crate::tasks::{TaskTrigger, ANY_CONNECTOR};
    if connector.workspace_id != view.workspace_id || !view.connector_access.allows(&connector.id) || !connector.is_connected() {
        return false;
    }
    let listened: Vec<(&String, &String)> = view
        .tasks
        .iter()
        .filter_map(|t| match &t.definition.trigger {
            TaskTrigger::ConnectorEvent { connector_id, event, .. } => Some((connector_id, event)),
            _ => None,
        })
        .collect();
    let events = connector.events();
    listened.is_empty() || listened.iter().any(|(id, event)| (*id == ANY_CONNECTOR || **id == connector.id) && events.contains(&event.as_str()))
}

/// Something that happened in a connector: a new e-mail, a changed calendar event…
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectorEvent {
    pub id: String,
    pub connector_id: String,
    pub kind: String,
    /// Same key, same item: reported once.
    pub key: String,
    /// What a task or a canvas gets (an e-mail's sender and subject, an event's title…).
    #[ts(type = "unknown")]
    pub data: serde_json::Value,
    pub at: String,
}

/// Whether an event's data matches a filter, without any AI. Every word must match:
/// `field:value` looks in that field, a bare word in any field. Case is ignored.
pub fn event_matches(filter: &str, data: &serde_json::Value) -> bool {
    fn text(value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::String(s) => s.to_lowercase(),
            serde_json::Value::Null => String::new(),
            other => other.to_string().to_lowercase(),
        }
    }
    filter.split_whitespace().all(|word| {
        let word = word.to_lowercase();
        match word.split_once(':') {
            Some((field, value)) if !field.is_empty() && data.get(field).is_some() => text(&data[field]).contains(value),
            _ => match data {
                serde_json::Value::Object(map) => map.values().any(|v| text(v).contains(&word)),
                other => text(other).contains(&word),
            },
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConfirmationStatus {
    Pending,
    Confirmed,
    Refused,
    /// Nobody answered in time, or the caller went away.
    Expired,
}

/// A call to an action the user confirms every time, waiting for their answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectorConfirmation {
    pub id: String,
    pub connector_id: String,
    pub workspace_id: String,
    pub action_id: String,
    /// Who asked: "view:<id>", "ai:<run id>" or "user".
    pub caller: String,
    /// What the action would send, as the user must see it before saying yes.
    #[ts(type = "unknown")]
    pub input: serde_json::Value,
    pub status: ConfirmationStatus,
    pub created_at: String,
    pub expires_at: String,
    pub answered_at: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::is_site_unreachable;

    #[test]
    fn filters_match_without_any_ai() {
        use super::event_matches;
        let mail = serde_json::json!({ "from": "Anne <anne@fournisseur.fr>", "subject": "Facture F-118", "snippet": "Montant" });
        assert!(event_matches("", &mail));
        assert!(event_matches("from:@fournisseur.fr facture", &mail));
        assert!(event_matches("subject:F-118", &mail));
        assert!(!event_matches("from:@autre.fr", &mail));
        assert!(!event_matches("facture devis", &mail));
    }

    #[test]
    fn a_site_that_does_not_answer_is_not_a_script_bug() {
        assert!(is_site_unreachable("cannot open https://portail.exemple.fr/: net::ERR_CONNECTION_TIMED_OUT"));
        assert!(is_site_unreachable("cannot open https://x.fr/: net::ERR_NAME_NOT_RESOLVED"));
        assert!(!is_site_unreachable("waitFor timed out: table.factures"));
    }
}
