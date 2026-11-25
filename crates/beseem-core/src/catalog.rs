//! Views as files: the JSON a view is exported to and imported from, and the presets
//! shipped with Beseem (the same format, plus a description).

use crate::entities::ViewLayout;
use crate::tasks::{ActionDefinition, TaskDefinition};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const VIEW_EXPORT_FORMAT: &str = "beseem.view";
pub const VIEW_EXPORT_VERSION: u32 = 1;
pub const MAX_IMPORT_HTML_BYTES: usize = 2_000_000;
pub const MAX_IMPORT_ENTRIES: usize = 500;
pub const MAX_IMPORT_VALUE_BYTES: usize = 1_000_000;

/// What a view is made of, without anything tied to one PC (accounts, sessions, history).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ExportedView {
    pub title: String,
    #[serde(default)]
    pub need: String,
    pub layout: ViewLayout,
    /// The current version's canvas.
    pub html: String,
    #[serde(default)]
    pub tasks: Vec<TaskDefinition>,
    #[serde(default)]
    pub actions: Vec<ActionDefinition>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportedEntry {
    pub key: String,
    #[ts(type = "unknown")]
    pub value: serde_json::Value,
}

/// Shown in the catalog for presets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ExportMeta {
    pub description: String,
    /// "hr" | "finance" | "management" | "assistant" | "other"
    pub category: String,
    /// Language of the view's texts ("fr", "en").
    pub locale: String,
}

/// A view as a file (`.beseem.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewExport {
    /// Always "beseem.view".
    pub format: String,
    pub version: u32,
    pub exported_at: String,
    pub view: ExportedView,
    /// The view's data, when it was exported with it.
    #[serde(default)]
    pub store: Option<Vec<ExportedEntry>>,
    #[serde(default)]
    pub meta: Option<ExportMeta>,
}

/// A preset of the catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CatalogEntry {
    pub id: String,
    pub export: ViewExport,
}
