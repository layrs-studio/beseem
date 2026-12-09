//! Built-in connectors to services with an API: Google (Drive, Docs, Sheets, Calendar)
//! through its own consent page, and any mailbox (Gmail included) through IMAP and SMTP
//! with an app password. Beseem keeps the token or the password in its vault, and every
//! action is a fixed call. Same rules as website connectors: reading actions run right
//! away, writing actions once the user approved them, everything in the journal.
//!
//! Why Gmail goes through IMAP: reading Gmail through Google's API needs "restricted"
//! scopes, and an OAuth client asking for them must pass Google's paid yearly security
//! assessment (CASA). Without them, Beseem's Google client only needs Google's free
//! verification, and its consent page shows no "unverified app" warning. A client that
//! passed the assessment (or a user's own client) turns them back on with
//! BESEEM_GOOGLE_RESTRICTED=1.

use crate::connectors::{ConnectorAction, ConnectorActionKind, ConnectorManifest};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ServiceProvider {
    Google,
    /// A mailbox reached with IMAP and SMTP (Gmail, iCloud, Yahoo, Fastmail, OVH…).
    Mail,
}

/// The service account a built-in connector uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectedService {
    pub provider: ServiceProvider,
    /// The account's e-mail address.
    pub account: String,
    /// What the user allowed on the consent page (`gmail`, `drive`, `calendar`), or
    /// `mail` for a mailbox.
    pub products: Vec<String>,
    /// The token was refused (revoked, password changed): the user must sign in again.
    pub needs_reconnect: bool,
    /// A mailbox signed in with Microsoft (Outlook.com, Hotmail, Microsoft 365) instead of
    /// an app password: Microsoft refuses passwords over IMAP and SMTP.
    #[serde(default)]
    pub microsoft: bool,
    /// When the user last signed in (or typed the password): tells a sign-in that just
    /// went through from the connector's other updates (its runs).
    #[serde(default)]
    pub connected_at: Option<String>,
}

impl ConnectedService {
    /// The default name of a built-in connection, with its account so that two
    /// connections of the same kind tell apart ("Gmail · anne@gmail.com").
    pub fn default_name(&self, gmail: bool) -> String {
        let kind = match self.provider {
            ServiceProvider::Google => "Google",
            ServiceProvider::Mail if self.microsoft => "Outlook",
            ServiceProvider::Mail if gmail => "Gmail",
            ServiceProvider::Mail => "E-mail",
        };
        format!("{kind} · {}", self.account)
    }
}

pub const GOOGLE_PRODUCTS: [&str; 3] = ["gmail", "drive", "calendar"];

/// The Google products a client may offer: Gmail only with restricted scopes.
pub fn google_products_offered(restricted: bool) -> Vec<&'static str> {
    GOOGLE_PRODUCTS.iter().copied().filter(|p| restricted || *p != "gmail").collect()
}

const SCOPE: &str = "https://www.googleapis.com/auth/";
pub const GMAIL_READ: &str = "https://www.googleapis.com/auth/gmail.readonly";
pub const GMAIL_COMPOSE: &str = "https://www.googleapis.com/auth/gmail.compose";
pub const DRIVE_READ: &str = "https://www.googleapis.com/auth/drive.readonly";
pub const DRIVE_FILE: &str = "https://www.googleapis.com/auth/drive.file";
pub const DOCS: &str = "https://www.googleapis.com/auth/documents";
pub const SHEETS: &str = "https://www.googleapis.com/auth/spreadsheets";
pub const CALENDAR: &str = "https://www.googleapis.com/auth/calendar.events";

/// The scopes asked for a product. `restricted`: the client may ask for Google's
/// restricted scopes (Gmail, all of Drive), which need the paid security assessment.
/// Without them, Drive covers the files Beseem created and any Doc or Sheet by its link.
pub fn google_scopes(product: &str, restricted: bool) -> &'static [&'static str] {
    match (product, restricted) {
        ("gmail", true) => &[GMAIL_READ, GMAIL_COMPOSE],
        ("drive", true) => &[DRIVE_READ, DRIVE_FILE, DOCS, SHEETS],
        ("drive", false) => &[DRIVE_FILE, DOCS, SHEETS],
        ("calendar", _) => &[CALENDAR],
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
        description: "Input {query: Gmail search, e.g. \"from:anne newer_than:7d\" or \"is:unread\" (empty: latest), max?: up to 50, default 20}. Returns id, threadId, from, to, subject, date, snippet, unread, webLink (opens it in Gmail).",
    },
    BuiltinAction {
        id: "gmail_read",
        kind: Read,
        product: "gmail",
        scope: GMAIL_READ,
        label: "Read an e-mail",
        description: "Input {id}. Returns from, to, cc, subject, date, text (plain text), attachments (file names), webLink.",
    },
    BuiltinAction {
        id: "gmail_links",
        kind: Read,
        product: "gmail",
        scope: GMAIL_READ,
        label: "Links to e-mails",
        description: "Input {mails: [{id, threadId?}], up to 100}. Returns [{id, webLink}]: where each e-mail opens in Gmail. Computed here, without reading the mailbox.",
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
        scope: DRIVE_FILE,
        label: "Search Drive files",
        description: "Input {query?: words in the name or content, type?: \"document\" | \"spreadsheet\" | \"presentation\" | \"pdf\" | \"folder\", max?: up to 50, default 20}. Returns id, name, type, modified, link, owner (latest first). Unless the user gave Beseem access to all of Drive, it only finds the files Beseem created: for another Doc or Sheet, ask the user for its link and use docs_read or sheets_read.",
    },
    BuiltinAction {
        id: "drive_read",
        kind: Read,
        product: "drive",
        scope: DRIVE_FILE,
        label: "Read a file",
        description: "Input {id: the file's id or link}. Google Docs and Slides as text, Google Sheets as rows per tab, text files as text. Same reach as drive_search.",
    },
    BuiltinAction {
        id: "docs_read",
        kind: Read,
        product: "drive",
        scope: DOCS,
        label: "Read a document",
        description: "Input {id: the Google Doc's id or link}. Any Google Doc the user can open, as text.",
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
        description: "Input {id: id or link, text}. Adds the text at the end of a Google Doc.",
    },
    BuiltinAction {
        id: "sheets_read",
        kind: Read,
        product: "drive",
        scope: SHEETS,
        label: "Read a spreadsheet",
        description: "Input {id: the Google Sheet's id or link (any Sheet the user can open), range?: A1 range such as \"Budget!A1:D50\" (default: the whole first tab)}. Returns the rows.",
    },
    BuiltinAction {
        id: "sheets_append",
        kind: Write,
        product: "drive",
        scope: SHEETS,
        label: "Add rows to a spreadsheet",
        description: "Input {id: id or link, rows: [[cell, …], …], tab?: tab name (default: the first)}. Adds the rows after the last filled one.",
    },
    BuiltinAction {
        id: "sheets_update",
        kind: Write,
        product: "drive",
        scope: SHEETS,
        label: "Write cells",
        description: "Input {id: id or link, range: A1 range such as \"Budget!B2\", rows: [[cell, …], …]}. Replaces those cells.",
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

pub const MAIL_PRODUCT: &str = "mail";

/// The mailbox connector's actions (`scope` unused: the password allows them all).
pub const MAIL_ACTIONS: &[BuiltinAction] = &[
    BuiltinAction {
        id: "mail_search",
        kind: Read,
        product: MAIL_PRODUCT,
        scope: "",
        label: "Search e-mails",
        description: "Input {query: e.g. \"from:anne newer_than:7d\", \"is:unread\", \"subject:facture\", \"in:sent to:anne\" (the user's sent e-mails) or words (empty: latest; Gmail mailboxes accept all of Gmail's search), max?: up to 50, default 20}. Returns id, messageId, from, to, subject, date, snippet, unread, webLink (latest first).",
    },
    BuiltinAction {
        id: "mail_read",
        kind: Read,
        product: MAIL_PRODUCT,
        scope: "",
        label: "Read an e-mail",
        description: "Input {id: from mail_search}. Returns from, to, cc, subject, date, text (plain text), attachments (file names), webLink.",
    },
    BuiltinAction {
        id: "mail_links",
        kind: Read,
        product: MAIL_PRODUCT,
        scope: "",
        label: "Links to e-mails",
        description: "Input {mails: [{id, messageId?, subject?}], up to 100}. Returns [{id, webLink}]: where each e-mail opens in the mailbox's webmail, null when it has none (iCloud, Outlook, most others: read it with mail_read). Computed here, without reading the mailbox.",
    },
    BuiltinAction {
        id: "mail_draft",
        kind: Write,
        product: MAIL_PRODUCT,
        scope: "",
        label: "Prepare a draft",
        description: "Input {to, subject, body (plain text), cc?, replyTo?: id of the e-mail answered}. Puts a draft in the mailbox's drafts; the user reviews and sends it.",
    },
    BuiltinAction {
        id: "mail_send",
        kind: Write,
        product: MAIL_PRODUCT,
        scope: "",
        label: "Send an e-mail",
        description: "Input {to, subject, body (plain text), cc?, replyTo?: id of the e-mail answered}. Sends it right away.",
    },
];

/// The mailbox connector's declaration.
pub fn mail_manifest() -> ConnectorManifest {
    ConnectorManifest {
        name: "E-mail".into(),
        start: String::new(),
        hosts: vec![],
        has_login: false,
        events: vec![],
        actions: MAIL_ACTIONS
            .iter()
            .map(|a| ConnectorAction {
                id: a.id.into(),
                kind: a.kind,
                label: a.label.into(),
                description: a.description.into(),
                source_hash: builtin_hash(ServiceProvider::Mail, a.id),
            })
            .collect(),
    }
}

/// Fingerprint of a built-in action: fixed code, so an approval holds until Beseem
/// changes what the action does.
pub fn builtin_hash(provider: ServiceProvider, action: &str) -> String {
    let provider = match provider {
        ServiceProvider::Google => "google",
        ServiceProvider::Mail => "mail",
    };
    format!("builtin:{provider}:{action}:1")
}

/// A reading action Beseem added to a built-in connector after it was connected (its
/// manifest is the one of that day): mail_links, gmail_links. Only for a product the
/// connector already reads, so nothing the user did not grant comes with it.
pub fn added_action(provider: ServiceProvider, manifest: &ConnectorManifest, id: &str) -> Option<ConnectorAction> {
    let (actions, current) = match provider {
        ServiceProvider::Mail => (MAIL_ACTIONS, mail_manifest()),
        ServiceProvider::Google => {
            let granted: Vec<String> = GOOGLE_ACTIONS.iter().filter(|a| manifest.actions.iter().any(|m| m.id == a.id)).map(|a| a.scope.to_string()).collect();
            (GOOGLE_ACTIONS, google_manifest(&granted))
        }
    };
    let added = actions.iter().find(|a| a.id == id && a.kind == Read)?;
    if !manifest.actions.iter().any(|m| actions.iter().any(|a| a.id == m.id && a.product == added.product)) {
        return None;
    }
    current.actions.into_iter().find(|a| a.id == id)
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
        events: vec![],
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
    scope.starts_with(SCOPE) && GOOGLE_PRODUCTS.iter().any(|p| google_scopes(p, true).contains(&scope))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_follows_what_the_user_granted() {
        let scopes: Vec<String> = [GMAIL_READ, CALENDAR].map(String::from).to_vec();
        let manifest = google_manifest(&scopes);
        let ids: Vec<&str> = manifest.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["gmail_search", "gmail_read", "gmail_links", "calendar_events", "calendar_create"]);
        assert_eq!(google_products(&scopes), ["gmail", "calendar"]);
        assert!(manifest.actions.iter().all(|a| a.source_hash.starts_with("builtin:google:")));
    }

    #[test]
    fn without_restricted_scopes_gmail_and_all_of_drive_are_not_asked() {
        assert_eq!(google_products_offered(false), ["drive", "calendar"]);
        assert!(google_scopes("gmail", false).is_empty());
        let asked: Vec<&str> = ["drive", "calendar"].iter().flat_map(|p| google_scopes(p, false).iter().copied()).collect();
        assert!(!asked.contains(&DRIVE_READ) && !asked.contains(&GMAIL_READ) && !asked.contains(&GMAIL_COMPOSE));
        // What Drive still does with drive.file, Docs and Sheets.
        let scopes: Vec<String> = asked.iter().map(|s| s.to_string()).collect();
        let ids: Vec<String> = google_manifest(&scopes).actions.into_iter().map(|a| a.id).collect();
        for id in ["drive_search", "drive_read", "docs_read", "docs_create", "sheets_read", "sheets_append", "calendar_events"] {
            assert!(ids.iter().any(|i| i == id), "{id}");
        }
        assert_eq!(google_products(&scopes), ["drive", "calendar"]);
        assert!(mail_manifest().actions.iter().all(|a| a.source_hash.starts_with("builtin:mail:")));
    }

    #[test]
    fn link_actions_reach_connectors_made_before_them() {
        // A mailbox connected before mail_links existed.
        let mut old = mail_manifest();
        old.actions.retain(|a| a.id != "mail_links");
        let added = added_action(ServiceProvider::Mail, &old, "mail_links").unwrap();
        assert_eq!((added.kind, added.source_hash.as_str()), (Read, "builtin:mail:mail_links:1"));
        // Writes are never added this way, nor actions of another product.
        assert!(added_action(ServiceProvider::Mail, &old, "mail_send").is_none() && added_action(ServiceProvider::Mail, &old, "nope").is_none());
        let mut gmail = google_manifest(&[GMAIL_READ.to_string(), GMAIL_COMPOSE.to_string()]);
        gmail.actions.retain(|a| a.id != "gmail_links");
        assert!(added_action(ServiceProvider::Google, &gmail, "gmail_links").is_some());
        assert!(added_action(ServiceProvider::Google, &gmail, "gmail_send").is_none(), "a write is not added");
        let drive_only = google_manifest(&[DRIVE_FILE.to_string()]);
        assert!(added_action(ServiceProvider::Google, &drive_only, "gmail_links").is_none(), "Gmail was not granted");
    }
}
