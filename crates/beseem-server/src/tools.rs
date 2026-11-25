//! The tools an AI turn uses to build and change its view. Every write checks that the
//! run is still running: a finished or interrupted turn cannot change the view.

use crate::orchestrator::{Commit, Orchestrator};
use crate::store::Store;
use crate::util::now_iso;
use anyhow::{anyhow, bail, Result};
use beseem_core::decide::{ReadModel, Write};
use beseem_core::*;
use serde_json::{json, Value};
use std::sync::Arc;

const MAX_HTML_BYTES: usize = 2_000_000;
const MAX_STORE_VALUE_BYTES: usize = 1_000_000;

#[derive(Debug, Clone)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub text: String,
    pub is_error: bool,
}

/// Name of the MCP server exposing these tools.
pub const MCP_SERVER_NAME: &str = "beseem";

/// Human label of a tool, shown in the view's timeline.
pub fn tool_label(name: &str) -> Option<&'static str> {
    Some(match name {
        "view_read" => "Lecture de la vue",
        "view_write" => "Construction de la vue",
        "view_edit" => "Modification de la vue",
        "view_set_title" => "Choix du titre",
        "view_set_layout" => "Placement de la boîte de demande",
        "store_list" => "Lecture des données",
        "store_set" => "Enregistrement des données",
        _ => return None,
    })
}

pub fn definitions() -> Vec<ToolDef> {
    let summary = json!({ "type": "string", "description": "One short sentence, in the user's language, describing what changed." });
    vec![
        ToolDef {
            name: "view_read",
            description: "Read the current view: title, the user's original need, current version number, prompt box position, the canvas HTML and the keys saved in the view's store.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "view_write",
            description: "Replace the whole canvas with a new self-contained HTML document. Creates a new version of the view that the user can undo. Prefer view_edit for small changes.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "html": { "type": "string", "description": "Complete HTML document (inline CSS and JS, no external resources)." },
                    "summary": summary,
                },
                "required": ["html", "summary"],
            }),
        },
        ToolDef {
            name: "view_edit",
            description: "Apply exact string replacements to the current canvas HTML. Each old_string must appear exactly once. Creates a new version of the view.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "edits": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Replacements applied in order.",
                        "items": {
                            "type": "object",
                            "properties": { "old_string": { "type": "string" }, "new_string": { "type": "string" } },
                            "required": ["old_string", "new_string"],
                        },
                    },
                    "summary": summary,
                },
                "required": ["edits", "summary"],
            }),
        },
        ToolDef {
            name: "view_set_title",
            description: "Rename the view (short, in the user's language, max 60 characters).",
            input_schema: json!({
                "type": "object",
                "properties": { "title": { "type": "string", "minLength": 1, "maxLength": 60 } },
                "required": ["title"],
            }),
        },
        ToolDef {
            name: "view_set_layout",
            description: "Choose where the prompt box sits for this view: 'bottom' (default), 'right' (side panel, good for tables and reviews), 'top' (thin bar, frees vertical space for grids), 'collapsed' (small button, for dashboards).",
            input_schema: json!({
                "type": "object",
                "properties": { "prompt_dock": { "type": "string", "enum": ["bottom", "right", "top", "collapsed"] } },
                "required": ["prompt_dock"],
            }),
        },
        ToolDef {
            name: "store_list",
            description: "List the values saved in this view's store (the view's own data).",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "store_set",
            description: "Save a JSON value in this view's store under a key. The canvas reads it with beseem.store.get(key) and is notified of the change. A null value deletes the key.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string", "minLength": 1, "maxLength": 200 },
                    "value": { "description": "Any JSON value. null deletes the key." },
                },
                "required": ["key", "value"],
            }),
        },
    ]
}

/// The tools bound to one run.
pub struct ViewToolkit {
    orch: Arc<Orchestrator>,
    run_id: String,
}

impl ViewToolkit {
    pub fn new(orch: Arc<Orchestrator>, run_id: String) -> Self {
        Self { orch, run_id }
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// The run and its view, if the run may still change the view.
    fn context(&self, store: &Store) -> Result<(Run, View)> {
        let run = store.run(&self.run_id).filter(|r| r.status == RunStatus::Running);
        let Some(run) = run else { bail!("This run is no longer active.") };
        let Some(view) = store.view(&run.view_id).filter(|v| v.archived_at.is_none()) else {
            bail!("The view no longer exists.")
        };
        Ok((run, view))
    }

    fn current_html(store: &Store, view: &View) -> String {
        if view.current_version == 0 {
            return String::new();
        }
        store.version(&view.id, view.current_version).map(|v| v.html).unwrap_or_default()
    }

    pub async fn call(&self, name: &str, args: Value) -> ToolResult {
        // Tool work is short and synchronous (database only).
        match self.call_inner(name, &args) {
            Ok(text) => ToolResult { text, is_error: false },
            Err(error) => ToolResult { text: format!("Error: {error}"), is_error: true },
        }
    }

    fn call_inner(&self, name: &str, args: &Value) -> Result<String> {
        let str_arg = |key: &str| -> Result<String> {
            args.get(key).and_then(Value::as_str).map(str::to_string).ok_or_else(|| anyhow!("missing string argument `{key}`"))
        };
        match name {
            "view_read" => self.orch.read(|store| {
                let (_, view) = self.context(store)?;
                let keys: Vec<String> = store.store_entries(&view.id).into_iter().map(|e| e.key).collect();
                Ok(serde_json::to_string_pretty(&json!({
                    "title": view.title,
                    "need": view.need,
                    "currentVersion": view.current_version,
                    "promptDock": view.layout.prompt_dock,
                    "storeKeys": keys,
                    "html": Self::current_html(store, &view),
                }))?)
            }),
            "view_write" => {
                let html = str_arg("html")?;
                let version = self.commit_version(|_, _| Ok(html), &summary_of(args))?;
                Ok(format!("Saved as version {version}."))
            }
            "view_edit" => {
                let edits: Vec<Edit> = serde_json::from_value(args.get("edits").cloned().unwrap_or(Value::Null))
                    .map_err(|_| anyhow!("`edits` must be a list of {{old_string, new_string}}"))?;
                if edits.is_empty() {
                    bail!("`edits` is empty.");
                }
                let version = self.commit_version(
                    move |store, view| {
                        let mut html = Self::current_html(store, view);
                        if html.is_empty() {
                            bail!("The view is empty: use view_write first.");
                        }
                        for (i, edit) in edits.iter().enumerate() {
                            html = apply_edit(&html, edit).map_err(|e| anyhow!("Edit {}: {e}", i + 1))?;
                        }
                        Ok(html)
                    },
                    &summary_of(args),
                )?;
                Ok(format!("Saved as version {version}."))
            }
            "view_set_title" => {
                let title: String = str_arg("title")?.trim().chars().take(60).collect();
                if title.is_empty() {
                    bail!("The title is empty.");
                }
                self.update_view(|view| view.title = title.clone())?;
                Ok(format!("Title set to \"{title}\"."))
            }
            "view_set_layout" => {
                let dock = PromptDock::parse(&str_arg("prompt_dock")?)
                    .ok_or_else(|| anyhow!("prompt_dock must be bottom, right, top or collapsed"))?;
                self.update_view(|view| view.layout.prompt_dock = dock)?;
                Ok(format!("Prompt box set to {}.", dock.as_str()))
            }
            "store_list" => self.orch.read(|store| {
                let (_, view) = self.context(store)?;
                Ok(serde_json::to_string_pretty(&store.store_entries(&view.id))?)
            }),
            "store_set" => {
                let key = str_arg("key")?;
                if key.is_empty() || key.len() > 200 {
                    bail!("Invalid key.");
                }
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                if value.to_string().len() > MAX_STORE_VALUE_BYTES {
                    bail!("Value too large.");
                }
                let deleted = value.is_null();
                self.orch.commit(|store| {
                    let (_, view) = self.context(store)?;
                    let write = if deleted {
                        Write::DeleteStoreValue { view_id: view.id.clone(), key: key.clone() }
                    } else {
                        Write::SetStoreValue { view_id: view.id.clone(), key: key.clone(), value, at: now_iso() }
                    };
                    Ok(Some(Commit {
                        writes: vec![write],
                        events: vec![DomainEvent::ViewStoreChanged { view_id: view.id, key: key.clone() }],
                        ..Default::default()
                    }))
                })?;
                Ok(if deleted { format!("Deleted \"{key}\".") } else { format!("Saved \"{key}\".") })
            }
            other => bail!("Unknown tool `{other}`."),
        }
    }

    /// Creates a new version from the current state, atomically.
    fn commit_version(&self, build: impl FnOnce(&Store, &View) -> Result<String>, summary: &str) -> Result<u32> {
        self.orch.write(|store| {
            let (run, view) = self.context(store)?;
            let html = build(store, &view)?;
            if html.len() > MAX_HTML_BYTES {
                bail!("The canvas is too large (max {MAX_HTML_BYTES} bytes).");
            }
            let now = now_iso();
            let version = view.latest_version + 1;
            let body = ViewVersion {
                view_id: view.id.clone(),
                version,
                html,
                summary: summary.to_string(),
                author: VersionAuthor::Ai,
                run_id: Some(run.id.clone()),
                created_at: now.clone(),
            };
            let item = Item {
                id: format!("{}:v{version}", run.id),
                view_id: view.id.clone(),
                run_id: run.id.clone(),
                kind: ItemKind::ViewChange,
                text: summary.to_string(),
                tool_name: None,
                tool_status: None,
                version: Some(version),
                streaming: false,
                created_at: now.clone(),
                updated_at: now.clone(),
            };
            let commit = Commit {
                events: vec![
                    DomainEvent::ViewVersionAdded { version: body.info() },
                    DomainEvent::ViewUpserted {
                        view: View { current_version: version, latest_version: version, updated_at: now, ..view },
                    },
                    DomainEvent::ItemUpserted { item },
                ],
                writes: vec![Write::InsertVersion(body)],
                ..Default::default()
            };
            Ok((Some(commit), version))
        })
    }

    fn update_view(&self, patch: impl FnOnce(&mut View)) -> Result<()> {
        self.orch.commit(|store| {
            let (_, mut view) = self.context(store)?;
            patch(&mut view);
            view.updated_at = now_iso();
            Ok(Some(Commit::events(vec![DomainEvent::ViewUpserted { view }])))
        })
    }
}

#[derive(serde::Deserialize)]
struct Edit {
    old_string: String,
    new_string: String,
}

fn apply_edit(html: &str, edit: &Edit) -> Result<String> {
    if edit.old_string.is_empty() {
        bail!("old_string is empty.");
    }
    let Some(first) = html.find(&edit.old_string) else { bail!("old_string not found. Read the view again.") };
    if html[first + edit.old_string.len()..].contains(&edit.old_string) {
        bail!("old_string appears more than once; add context.");
    }
    Ok(format!("{}{}{}", &html[..first], edit.new_string, &html[first + edit.old_string.len()..]))
}

fn summary_of(args: &Value) -> String {
    let summary = args.get("summary").and_then(Value::as_str).unwrap_or("Mise à jour de la vue").trim();
    summary.chars().take(300).collect()
}
