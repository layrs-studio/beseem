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

/// Brings a view made from a preset up to the preset's current canvas, tasks and actions,
/// keeping its data, its connections and the models the user chose for its tasks.
/// Returns the new version number.
pub fn upgrade_view(orch: &crate::orchestrator::Orchestrator, view_id: &str, preset_id: &str) -> anyhow::Result<u32> {
    let preset = presets().into_iter().find(|p| p.id == preset_id).ok_or_else(|| anyhow::anyhow!("Unknown preset."))?;
    upgrade_view_from(orch, view_id, preset_id, preset.export)
}

/// The same from a given export (a preset file newer than the running server, say).
pub fn upgrade_view_from(orch: &crate::orchestrator::Orchestrator, view_id: &str, preset_id: &str, export: ViewExport) -> anyhow::Result<u32> {
    if export.format != VIEW_EXPORT_FORMAT || export.view.html.trim().is_empty() {
        anyhow::bail!("Not a view file.");
    }
    let source = export.view;
    orch.write(|store| {
        let view = store.view(view_id).filter(|v| v.archived_at.is_none()).ok_or_else(|| anyhow::anyhow!("View not found."))?;
        let now = now_iso();
        let mut tasks = Vec::new();
        for task in source.tasks.iter().take(MAX_TASKS_PER_VIEW) {
            let mut definition = task.clone().normalized().map_err(|_| anyhow::anyhow!("Invalid preset task."))?;
            match view.tasks.iter().find(|t| t.definition.id == definition.id) {
                Some(old) => definition.model = old.definition.model.clone(),
                None if matches!(definition.model, TaskModel::Custom { .. }) => definition.model = TaskModel::Fast,
                None => {}
            }
            tasks.push(ViewTask { definition, updated_by: Author::User, updated_at: now.clone() });
        }
        let mut actions = Vec::new();
        for action in source.actions.iter().take(MAX_ACTIONS_PER_VIEW) {
            let definition = action.clone().normalized().map_err(|_| anyhow::anyhow!("Invalid preset action."))?;
            if let ActionImpl::Task { task_id } = &definition.implementation {
                if !tasks.iter().any(|t| &t.definition.id == task_id) {
                    continue;
                }
            }
            actions.push(ViewAction { definition, updated_at: now.clone() });
        }
        let version = view.latest_version + 1;
        // A new preset release replaces the page: a major step.
        let previous = store.version(&view.id, view.latest_version).map(|v| v.label_parts());
        let (major, minor) = next_version_label(previous, VersionChange::Major);
        let body = ViewVersion {
            view_id: view.id.clone(),
            version,
            html: source.html.clone(),
            summary: format!("Mise à jour depuis le catalogue ({preset_id})"),
            restored_from: None,
            major,
            minor,
            author: VersionAuthor::System,
            run_id: None,
            created_at: now.clone(),
        };
        let view = View { current_version: version, latest_version: version, layout: source.layout.clone(), tasks, actions, updated_at: now, ..view };
        let commit = crate::orchestrator::Commit {
            events: vec![DomainEvent::ViewVersionAdded { version: body.info() }, DomainEvent::ViewUpserted { view }],
            writes: vec![Write::InsertVersion(body)],
            ..Default::default()
        };
        Ok((Some(commit), version))
    })
}
