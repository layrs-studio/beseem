//! Built-in connectors to services with an API (Google first): the user signs in once
//! with the service's own consent page, Beseem keeps the token in its vault, and every
//! action is a fixed API call. Same rules as website connectors: reading actions run
//! right away, writing actions once the user approved them, everything in the journal.

use crate::connectors::{ConnectorAction, ConnectorActionKind, ConnectorManifest};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ServiceProvider {
    Google,
}

/// The service account a built-in connector uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectedService {
    pub provider: ServiceProvider,
    /// The account's e-mail address.
    pub account: String,
    /// What the user allowed on the consent page (`gmail`, `drive`, `calendar`).
    pub products: Vec<String>,
    /// The token was refused (revoked, password changed): the user must sign in again.
    pub needs_reconnect: bool,
}

pub const GOOGLE_PRODUCTS: [&str; 3] = ["gmail", "drive", "calendar"];

const SCOPE: &str = "https://www.googleapis.com/auth/";
pub const GMAIL_READ: &str = "https://www.googleapis.com/auth/gmail.readonly";
pub const GMAIL_COMPOSE: &str = "https://www.googleapis.com/auth/gmail.compose";
pub const DRIVE_READ: &str = "https://www.googleapis.com/auth/drive.readonly";
pub const DRIVE_FILE: &str = "https://www.googleapis.com/auth/drive.file";
pub const DOCS: &str = "https://www.googleapis.com/auth/documents";
pub const SHEETS: &str = "https://www.googleapis.com/auth/spreadsheets";
pub const CALENDAR: &str = "https://www.googleapis.com/auth/calendar.events";

/// The scopes asked for a product.
pub fn google_scopes(product: &str) -> &'static [&'static str] {
    match product {
        "gmail" => &[GMAIL_READ, GMAIL_COMPOSE],
        "drive" => &[DRIVE_READ, DRIVE_FILE, DOCS, SHEETS],
        "calendar" => &[CALENDAR],
        _ => &[],
    }
}

/// One action of the Google connector.
pub struct BuiltinAction {
    pub id: &'static str,
    pub kind: ConnectorActionKind,
    pub product: &'static str,
    /// The scope the call needs (granted on the consent page).
    pub scope: &'static str,
    pub label: &'static str,
    /// For the AI: what it does and its input.
    pub description: &'static str,
}

use ConnectorActionKind::{Read, Write};

pub const GOOGLE_ACTIONS: &[BuiltinAction] = &[
    BuiltinAction {
        id: "gmail_search",
        kind: Read,
        product: "gmail",
        scope: GMAIL_READ,
        label: "Search e-mails",
        description: "Input {query: Gmail search, e.g. \"from:anne newer_than:7d\" or \"is:unread\" (empty: latest), max?: up to 50, default 20}. Returns id, threadId, from, to, subject, date, snippet, unread.",
    },
    BuiltinAction {
        id: "gmail_read",
        kind: Read,
        product: "gmail",
        scope: GMAIL_READ,
        label: "Read an e-mail",
        description: "Input {id}. Returns from, to, cc, subject, date, text (plain text), attachments (file names).",
    },
    BuiltinAction {
        id: "gmail_draft",
        kind: Write,
        product: "gmail",
        scope: GMAIL_COMPOSE,
        label: "Prepare a draft",
        description: "Input {to, subject, body (plain text), cc?, replyTo?: id of the e-mail answered}. Creates a draft the user reviews and sends from Gmail.",
    },
    BuiltinAction {
        id: "gmail_send",
        kind: Write,
        product: "gmail",
        scope: GMAIL_COMPOSE,
        label: "Send an e-mail",
        description: "Input {to, subject, body (plain text), cc?, replyTo?: id of the e-mail answered}. Sends it right away.",
    },
    BuiltinAction {
        id: "drive_search",
        kind: Read,
        product: "drive",
        scope: DRIVE_READ,
        label: "Search Drive files",
        description: "Input {query?: words in the name or content, type?: \"document\" | \"spreadsheet\" | \"presentation\" | \"pdf\" | \"folder\", max?: up to 50, default 20}. Returns id, name, type, modified, link, owner (latest first).",
    },
    BuiltinAction {
        id: "drive_read",
        kind: Read,
        product: "drive",
        scope: DRIVE_READ,
        label: "Read a file",
        description: "Input {id}. Google Docs and Slides as text, Google Sheets as rows per tab, text files as text.",
    },
    BuiltinAction {
        id: "docs_create",
        kind: Write,
        product: "drive",
        scope: DOCS,
        label: "Create a document",
        description: "Input {title, text?}. Creates a Google Doc; returns id and link.",
    },
    BuiltinAction {
        id: "docs_append",
        kind: Write,
        product: "drive",
        scope: DOCS,
        label: "Add text to a document",
        description: "Input {id, text}. Adds the text at the end of a Google Doc.",
    },
    BuiltinAction {
        id: "sheets_read",
        kind: Read,
        product: "drive",
        scope: DRIVE_READ,
        label: "Read a spreadsheet",
        description: "Input {id, range?: A1 range such as \"Budget!A1:D50\" (default: the whole first tab)}. Returns the rows.",
    },
    BuiltinAction {
        id: "sheets_append",
        kind: Write,
        product: "drive",
        scope: SHEETS,
        label: "Add rows to a spreadsheet",
        description: "Input {id, rows: [[cell, …], …], tab?: tab name (default: the first)}. Adds the rows after the last filled one.",
    },
    BuiltinAction {
        id: "sheets_update",
        kind: Write,
        product: "drive",
        scope: SHEETS,
        label: "Write cells",
        description: "Input {id, range: A1 range such as \"Budget!B2\", rows: [[cell, …], …]}. Replaces those cells.",
    },
    BuiltinAction {
        id: "sheets_create",
        kind: Write,
        product: "drive",
        scope: SHEETS,
        label: "Create a spreadsheet",
        description: "Input {title, rows?: [[cell, …], …]}. Creates a Google Sheet; returns id and link.",
    },
    BuiltinAction {
        id: "calendar_events",
        kind: Read,
        product: "calendar",
        scope: CALENDAR,
        label: "Read the calendar",
        description: "Input {from?: date or date-time (default: now), to?: (default: 7 days later), query?: words, max?: up to 100, default 50}. Events of the main calendar: id, title, start, end, location, attendees, link.",
    },
    BuiltinAction {
        id: "calendar_create",
        kind: Write,
        product: "calendar",
        scope: CALENDAR,
        label: "Add an event",
        description: "Input {title, start, end: date-time such as \"2026-12-01T14:00\" (local time) or a date \"2026-12-01\" for a whole day, description?, location?, attendees?: [e-mails]}. Adds it to the main calendar (attendees get no invitation e-mail).",
    },
];

/// Fingerprint of a built-in action: fixed code, so an approval holds until Beseem
/// changes what the action does.
pub fn builtin_hash(provider: ServiceProvider, action: &str) -> String {
    let provider = match provider {
        ServiceProvider::Google => "google",
    };
    format!("builtin:{provider}:{action}:1")
}

/// The products a set of granted scopes covers (every scope of the product granted).
pub fn google_products(scopes: &[String]) -> Vec<String> {
    GOOGLE_PRODUCTS
        .iter()
        .filter(|p| GOOGLE_ACTIONS.iter().filter(|a| a.product == **p).any(|a| scopes.iter().any(|s| s == a.scope)))
        .map(|p| p.to_string())
        .collect()
}

/// The actions the granted scopes allow.
pub fn google_manifest(scopes: &[String]) -> ConnectorManifest {
    ConnectorManifest {
        name: "Google".into(),
        start: String::new(),
        hosts: vec![],
        has_login: false,
        actions: GOOGLE_ACTIONS
            .iter()
            .filter(|a| scopes.iter().any(|s| s == a.scope))
            .map(|a| ConnectorAction {
                id: a.id.into(),
                kind: a.kind,
                label: a.label.into(),
                description: a.description.into(),
                source_hash: builtin_hash(ServiceProvider::Google, a.id),
            })
            .collect(),
    }
}

/// Every scope Beseem may ask Google for (a consent answer is filtered with it).
pub fn is_google_scope(scope: &str) -> bool {
    scope.starts_with(SCOPE) && GOOGLE_PRODUCTS.iter().any(|p| google_scopes(p).contains(&scope))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_follows_what_the_user_granted() {
        let scopes: Vec<String> = [GMAIL_READ, CALENDAR].map(String::from).to_vec();
        let manifest = google_manifest(&scopes);
        let ids: Vec<&str> = manifest.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["gmail_search", "gmail_read", "calendar_events", "calendar_create"]);
        assert_eq!(google_products(&scopes), ["gmail", "calendar"]);
        assert!(manifest.actions.iter().all(|a| a.source_hash.starts_with("builtin:google:")));
    }
}
