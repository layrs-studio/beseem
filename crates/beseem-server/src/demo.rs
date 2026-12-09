//! The example data of presets ([`DemoData`]): it shows how a view looks until real data
//! arrives, then goes away by itself, through the normal store writes (open canvases get
//! the changes).

use crate::store::Store;
use beseem_core::connectors::feeds_view;
use beseem_core::decide::{ReadModel, Write};
use beseem_core::*;
use std::collections::{BTreeSet, HashMap};

/// What a commit's events call for: the example data of the views that real data can now
/// reach (a connection feeding them was connected or allowed, or one of their tasks
/// completed), as deletions plus their events. Run in the commit's transaction, after
/// its events are applied.
pub fn cleanup<'a>(store: &Store, events: impl Iterator<Item = &'a DomainEvent>, now: &str) -> (Vec<Write>, Vec<DomainEvent>) {
    let mut due = BTreeSet::new();
    for event in events {
        match event {
            DomainEvent::ConnectorUpserted { connector } if connector.is_connected() => {
                for view in store.views_in_workspace(&connector.workspace_id) {
                    if view.demo_data.is_some() && view.archived_at.is_none() && feeds_view(&view, connector) {
                        due.insert(view.id);
                    }
                }
            }
            DomainEvent::ViewUpserted { view } if view.demo_data.is_some() && view.archived_at.is_none() => {
                if store.connectors_in_workspace(&view.workspace_id).iter().any(|k| feeds_view(view, k)) {
                    due.insert(view.id.clone());
                }
            }
            DomainEvent::RunUpserted { run } if run.is_task() && run.status == RunStatus::Completed => {
                due.insert(run.view_id.clone());
            }
            _ => {}
        }
    }
    let (mut writes, mut out) = (Vec::new(), Vec::new());
    for view_id in due {
        let Some(view) = store.view(&view_id).filter(|v| v.archived_at.is_none()) else { continue };
        let Some(demo) = view.demo_data.clone() else { continue };
        let entries: HashMap<String, String> = store.store_entries(&view.id).into_iter().map(|e| (e.key, e.updated_at)).collect();
        for key in demo.keys {
            // Written again since the import: real data now, kept.
            if entries.get(&key).is_some_and(|at| *at == demo.written_at) {
                writes.push(Write::DeleteStoreValue { view_id: view.id.clone(), key: key.clone() });
                out.push(DomainEvent::ViewStoreChanged { view_id: view.id.clone(), key });
            }
        }
        out.push(DomainEvent::ViewUpserted { view: View { demo_data: None, updated_at: now.into(), ..view } });
    }
    (writes, out)
}
