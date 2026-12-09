//! Exporting views to files, and the presets shipped with Beseem (`presets/*.json`,
//! embedded at build time).

use crate::store::Store;
use crate::util::now_iso;
use beseem_core::decide::ReadModel;
use beseem_core::*;

/// The presets of the catalog, in display order.
const PRESETS: &[(&str, &str)] = &[
    ("leave-tracker", include_str!("../../../presets/leave-tracker.json")),
    ("expense-dashboard", include_str!("../../../presets/expense-dashboard.json")),
    ("unpaid-invoices", include_str!("../../../presets/unpaid-invoices.json")),
    ("one-on-ones", include_str!("../../../presets/one-on-ones.json")),
    ("onboarding", include_str!("../../../presets/onboarding.json")),
    ("executive-week", include_str!("../../../presets/executive-week.json")),
    ("priority-inbox", include_str!("../../../presets/priority-inbox.json")),
];

/// The catalog's presets. A preset that does not parse is left out (and logged).
pub fn presets() -> Vec<CatalogEntry> {
    PRESETS
        .iter()
        .filter_map(|(id, raw)| match serde_json::from_str::<ViewExport>(raw) {
            Ok(export) => Some(CatalogEntry { id: (*id).to_string(), export }),
            Err(error) => {
                tracing::error!(id, %error, "invalid preset");
                None
            }
        })
        .collect()
}

/// A view as a file: its current canvas, tasks and shared actions, and its data if asked.
pub fn export_view(store: &Store, view_id: &str, with_data: bool) -> Option<ViewExport> {
    let view = store.view(view_id)?;
    let html = if view.current_version > 0 { store.version(view_id, view.current_version)?.html } else { String::new() };
    // Example data still untouched stays marked, so that a copy clears it too.
    let demo = |key: &str, at: &str| view.demo_data.as_ref().is_some_and(|d| d.written_at == at && d.keys.iter().any(|k| k == key));
    let store_entries = with_data.then(|| {
        store
            .store_entries(view_id)
            .into_iter()
            .map(|e| ExportedEntry { demo: demo(&e.key, &e.updated_at).then_some(true), key: e.key, value: e.value })
            .collect()
    });
    Some(ViewExport {
        format: VIEW_EXPORT_FORMAT.into(),
        version: VIEW_EXPORT_VERSION,
        exported_at: now_iso(),
        view: ExportedView {
            title: view.title,
            need: view.need,
            layout: view.layout,
            html,
            tasks: view.tasks.into_iter().map(|t| t.definition).collect(),
            actions: view.actions.into_iter().map(|a| a.definition).collect(),
        },
        store: store_entries,
        meta: None,
    })
}
