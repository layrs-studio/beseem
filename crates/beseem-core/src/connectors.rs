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
}

pub const MAX_CONNECTOR_SCRIPT_BYTES: usize = 200_000;
pub const MAX_CONNECTOR_OUTPUT_BYTES: usize = 1_000_000;
