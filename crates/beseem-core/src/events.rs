//! Events carry the whole entity (state-carrying upserts), not deltas, as in T3 Code's
//! orchestrator v2: a client that missed events can always catch up with a snapshot.

use crate::entities::{Account, Item, Run, View, ViewVersionInfo, Workspace};
use crate::memory_graph::{MemoryEdge, MemoryNode};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type")]
#[ts(export)]
pub enum DomainEvent {
    #[serde(rename = "workspace.upserted")]
    WorkspaceUpserted { workspace: Workspace },
    #[serde(rename = "account.upserted")]
    AccountUpserted { account: Account },
    #[serde(rename = "account.removed", rename_all = "camelCase")]
    AccountRemoved { account_id: String },
    #[serde(rename = "view.upserted")]
    ViewUpserted { view: View },
    #[serde(rename = "view.version.added")]
    ViewVersionAdded { version: ViewVersionInfo },
    #[serde(rename = "run.upserted")]
    RunUpserted { run: Run },
    #[serde(rename = "item.upserted")]
    ItemUpserted { item: Item },
    #[serde(rename = "view.store.changed", rename_all = "camelCase")]
    ViewStoreChanged { view_id: String, key: String },
    #[serde(rename = "memory.node.upserted")]
    MemoryNodeUpserted { node: MemoryNode },
    #[serde(rename = "memory.node.removed", rename_all = "camelCase")]
    MemoryNodeRemoved { workspace_id: String, node_id: String },
    #[serde(rename = "memory.edge.upserted")]
    MemoryEdgeUpserted { edge: MemoryEdge },
    #[serde(rename = "memory.edge.removed", rename_all = "camelCase")]
    MemoryEdgeRemoved { workspace_id: String, edge_id: String },
    /// Every node of these kinds was removed from the workspace's memory, with its links.
    #[serde(rename = "memory.cleared", rename_all = "camelCase")]
    MemoryCleared { workspace_id: String, kinds: Vec<crate::memory_graph::NodeKind> },
    /// A consolidation of a workspace's memory was queued, started or ended.
    #[serde(rename = "memory.consolidation.upserted")]
    MemoryConsolidationUpserted { consolidation: crate::memory_graph::MemoryConsolidation },
    /// A login's record; never any secret.
    #[serde(rename = "login.upserted")]
    LoginUpserted { login: crate::logins::SiteLogin },
    #[serde(rename = "login.removed", rename_all = "camelCase")]
    LoginRemoved { login_id: String },
    #[serde(rename = "connector.upserted")]
    ConnectorUpserted { connector: crate::connectors::Connector },
    #[serde(rename = "connector.removed", rename_all = "camelCase")]
    ConnectorRemoved { connector_id: String },
    /// A run was added to a connector's journal.
    #[serde(rename = "connector.run.recorded")]
    ConnectorRunRecorded { run: crate::connectors::ConnectorRun },
    /// A call waiting for the user's confirmation, or its answer.
    #[serde(rename = "connector.confirmation.upserted")]
    ConnectorConfirmationUpserted { confirmation: crate::connectors::ConnectorConfirmation },
    /// A connector was checked for an event: where it is now (`cursor`), and what is new.
    #[serde(rename = "connector.events.detected", rename_all = "camelCase")]
    ConnectorEventsDetected { connector_id: String, kind: String, cursor: String, events: Vec<crate::connectors::ConnectorEvent> },
    /// A source's definition or state (its data is stored apart, never in an event).
    #[serde(rename = "source.upserted")]
    SourceUpserted { source: crate::sources::Source },
    #[serde(rename = "source.removed", rename_all = "camelCase")]
    SourceRemoved { workspace_id: String, source_id: String },
}

impl DomainEvent {
    pub fn type_name(&self) -> &'static str {
        match self {
            DomainEvent::WorkspaceUpserted { .. } => "workspace.upserted",
            DomainEvent::AccountUpserted { .. } => "account.upserted",
            DomainEvent::AccountRemoved { .. } => "account.removed",
            DomainEvent::ViewUpserted { .. } => "view.upserted",
            DomainEvent::ViewVersionAdded { .. } => "view.version.added",
            DomainEvent::RunUpserted { .. } => "run.upserted",
            DomainEvent::ItemUpserted { .. } => "item.upserted",
            DomainEvent::ViewStoreChanged { .. } => "view.store.changed",
            DomainEvent::MemoryNodeUpserted { .. } => "memory.node.upserted",
            DomainEvent::MemoryNodeRemoved { .. } => "memory.node.removed",
            DomainEvent::MemoryEdgeUpserted { .. } => "memory.edge.upserted",
            DomainEvent::LoginUpserted { .. } => "login.upserted",
            DomainEvent::LoginRemoved { .. } => "login.removed",
            DomainEvent::ConnectorUpserted { .. } => "connector.upserted",
            DomainEvent::ConnectorRemoved { .. } => "connector.removed",
            DomainEvent::ConnectorRunRecorded { .. } => "connector.run.recorded",
            DomainEvent::ConnectorConfirmationUpserted { .. } => "connector.confirmation.upserted",
            DomainEvent::ConnectorEventsDetected { .. } => "connector.events.detected",
            DomainEvent::SourceUpserted { .. } => "source.upserted",
            DomainEvent::SourceRemoved { .. } => "source.removed",
            DomainEvent::MemoryEdgeRemoved { .. } => "memory.edge.removed",
            DomainEvent::MemoryCleared { .. } => "memory.cleared",
            DomainEvent::MemoryConsolidationUpserted { .. } => "memory.consolidation.upserted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EventEnvelope {
    #[ts(type = "number")]
    pub sequence: u64,
    pub at: String,
    pub event: DomainEvent,
}
