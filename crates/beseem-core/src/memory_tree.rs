//! Changes to the tree of a workspace's memory, checked and applied together: the
//! ingestion agent's writes and the user's edits both go through here, so every
//! change is validated and recorded in the node's history the same way.

use crate::decide::{ReadModel, Write};
use crate::events::DomainEvent;
use crate::memory_graph::*;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LinkSpec {
    pub to: String,
    #[serde(default)]
    pub label: String,
}

/// One change asked for. Ids may be temporary ids given to nodes created earlier in
/// the same list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TreeChange {
    Create {
        #[serde(default)]
        temp_id: Option<String>,
        #[serde(default)]
        parent: Option<String>,
        title: String,
        #[serde(default)]
        short: String,
        #[serde(default, alias = "body")]
        long: String,
        #[serde(default)]
        links: Vec<LinkSpec>,
        /// Ids of the items the information comes from.
        #[serde(default)]
        items: Vec<String>,
        /// Nodes whose sources it takes too (a node split or merged keeps its provenance).
        #[serde(default)]
        sources_from: Vec<String>,
    },
    Update {
        id: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        short: Option<String>,
        #[serde(default, alias = "body")]
        long: Option<String>,
        #[serde(default)]
        items: Vec<String>,
        #[serde(default)]
        sources_from: Vec<String>,
    },
    Move {
        id: String,
        /// None: the top level.
        #[serde(default)]
        parent: Option<String>,
    },
    Delete {
        id: String,
        #[serde(default)]
        reason: String,
    },
    Restore {
        id: String,
    },
    Link {
        from: String,
        to: String,
        #[serde(default)]
        label: String,
    },
    Unlink {
        from: String,
        to: String,
    },
}

impl TreeChange {
    fn op(&self) -> &'static str {
        match self {
            TreeChange::Create { .. } => "create",
            TreeChange::Update { .. } => "update",
            TreeChange::Move { .. } => "move",
            TreeChange::Delete { .. } => "delete",
            TreeChange::Restore { .. } => "restore",
            TreeChange::Link { .. } => "link",
            TreeChange::Unlink { .. } => "unlink",
        }
    }
}

/// A refused change: `code` for the user's commands, `message` written for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for TreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn not_found(message: String) -> TreeError {
    TreeError { code: "memory_not_found", message }
}

fn invalid(message: String) -> TreeError {
    TreeError { code: "invalid_memory_change", message }
}

/// How many levels an ancestor walk follows at most (a guard against corrupt data).
const MAX_DEPTH: usize = 200;

pub type IdMaker<'r> = Box<dyn FnMut() -> String + 'r>;

/// Changes being prepared over the current state. Nothing is written until `finish`.
pub struct TreeTx<'r, R: ReadModel> {
    read: &'r R,
    workspace_id: String,
    by: MemoryAuthor,
    now: String,
    new_id: Option<IdMaker<'r>>,
    nodes: HashMap<String, MemoryNode>,
    node_order: Vec<String>,
    edges: HashMap<String, Option<MemoryEdge>>,
    edge_order: Vec<String>,
    temp_ids: HashMap<String, String>,
    history: Vec<MemoryChange>,
    /// Items a change may cite as its origin, with their source.
    pub items: HashMap<String, SourceRef>,
    /// The origin of a change that cites none (a batch of one item: that item).
    pub default_sources: Vec<SourceRef>,
    /// What was done, one line each, for the author.
    pub report: Vec<String>,
    /// Changes skipped without failing the others, with why.
    pub notes: Vec<String>,
}

impl<'r, R: ReadModel> TreeTx<'r, R> {
    pub fn new(read: &'r R, workspace_id: &str, by: MemoryAuthor, now: &str) -> Self {
        Self {
            read,
            workspace_id: workspace_id.into(),
            by,
            now: now.into(),
            new_id: None,
            nodes: HashMap::new(),
            node_order: Vec::new(),
            edges: HashMap::new(),
            edge_order: Vec::new(),
            temp_ids: HashMap::new(),
            history: Vec::new(),
            items: HashMap::new(),
            default_sources: Vec::new(),
            report: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// Allows creating nodes, with ids from `make`.
    pub fn with_ids(mut self, make: impl FnMut() -> String + 'r) -> Self {
        self.new_id = Some(Box::new(make));
        self
    }

    /// The id a change refers to: a temporary id of this list, or a node id ("[id]" too).
    fn resolve(&self, id: &str) -> String {
        let id = id.trim().trim_start_matches('[').trim_end_matches(']').trim();
        self.temp_ids.get(id).cloned().unwrap_or_else(|| id.to_string())
    }

    /// A node of this workspace, as changed so far.
    pub fn node(&self, id: &str) -> Option<MemoryNode> {
        match self.nodes.get(id) {
            Some(node) => Some(node.clone()),
            None => self.read.memory_node(id).filter(|n| n.workspace_id == self.workspace_id),
        }
    }

    fn edge(&self, id: &str) -> Option<MemoryEdge> {
        match self.edges.get(id) {
            Some(edge) => edge.clone(),
            None => self.read.memory_edge(id).filter(|e| e.workspace_id == self.workspace_id),
        }
    }

    fn live_topic(&self, id: &str) -> Result<MemoryNode, TreeError> {
        match self.node(id) {
            Some(node) if node.kind == NodeKind::Topic && node.deleted_at.is_some() => {
                Err(invalid(format!("[{id}] “{}” is deleted (restore it first if it is still right).", node.title)))
            }
            Some(node) if node.kind == NodeKind::Topic => Ok(node),
            Some(_) => Err(invalid(format!("[{id}] is a lexicon entry or a profile fact, not a node of the tree."))),
            None => Err(not_found(format!("No node of the tree has the id [{id}]."))),
        }
    }

    /// Children of a node (or the top level), deleted ones included.
    pub fn children(&self, parent: Option<&str>) -> Vec<MemoryNode> {
        let mut ids: Vec<String> = self.read.memory_children(&self.workspace_id, parent).into_iter().map(|n| n.id).collect();
        for id in &self.node_order {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids.iter().filter_map(|id| self.node(id)).filter(|n| n.kind == NodeKind::Topic && n.parent_id.as_deref() == parent).collect()
    }

    fn put(&mut self, node: MemoryNode) {
        if !self.node_order.contains(&node.id) {
            self.node_order.push(node.id.clone());
        }
        self.nodes.insert(node.id.clone(), node);
    }

    fn put_edge(&mut self, id: String, edge: Option<MemoryEdge>) {
        if !self.edge_order.contains(&id) {
            self.edge_order.push(id.clone());
        }
        self.edges.insert(id, edge);
    }

    /// Records a change in a node's history (the node is already put).
    fn record(&mut self, node_id: &str, op: ChangeOp, before: Option<NodeState>, change: impl FnOnce(&mut MemoryChange)) {
        let mut entry = MemoryChange {
            workspace_id: self.workspace_id.clone(),
            node_id: node_id.into(),
            at: self.now.clone(),
            by: self.by,
            op,
            before,
            target: None,
            label: String::new(),
            reason: String::new(),
            sources: Vec::new(),
        };
        change(&mut entry);
        self.history.push(entry);
        let counted = self.by != MemoryAuthor::Consolidation;
        if let Some(node) = self.nodes.get_mut(node_id) {
            if counted {
                node.changes += 1;
            }
            node.updated_at = self.now.clone();
        }
    }

    fn sources_for(&self, items: &[String]) -> Result<Vec<SourceRef>, TreeError> {
        if items.is_empty() {
            return Ok(self.default_sources.clone());
        }
        items
            .iter()
            .map(|item| {
                let item = item.trim();
                self.items.get(item).cloned().ok_or_else(|| invalid(format!("Unknown item id `{item}`: cite the ids of the items you were given.")))
            })
            .collect()
    }

    /// The sources of the items cited, then those of the nodes named in `from`.
    fn sources_with(&self, items: &[String], from: &[String]) -> Result<Vec<SourceRef>, TreeError> {
        let mut sources = self.sources_for(items)?;
        for id in from {
            let id = self.resolve(id);
            let node = self.node(&id).filter(|n| n.kind == NodeKind::Topic).ok_or_else(|| not_found(format!("No node of the tree has the id [{id}] (sources_from).")))?;
            for source in node.sources {
                if !sources.iter().any(|s| s.key() == source.key()) {
                    sources.push(source);
                }
            }
        }
        Ok(sources)
    }

    /// Checks that `parent` can hold `node_id` (none: a new node): a live node of the
    /// tree, and not the node itself or one of its descendants.
    fn check_parent(&self, node_id: Option<&str>, parent: &str) -> Result<MemoryNode, TreeError> {
        let found = self.live_topic(parent)?;
        let mut cursor = Some(found.clone());
        for _ in 0..MAX_DEPTH {
            let Some(current) = cursor else { return Ok(found) };
            if Some(current.id.as_str()) == node_id {
                return Err(invalid(format!("[{parent}] is inside the node being moved: a node cannot be filed under itself or its own children.")));
            }
            cursor = current.parent_id.as_deref().and_then(|p| self.node(p));
        }
        Err(invalid("The tree is too deep here.".into()))
    }

    /// Applies the changes in order; any refusal refuses them all.
    pub fn apply_all(&mut self, changes: Vec<TreeChange>) -> Result<(), TreeError> {
        if changes.is_empty() {
            return Err(invalid("No change given.".into()));
        }
        for (index, change) in changes.into_iter().enumerate() {
            let op = change.op();
            self.apply(change).map_err(|e| TreeError { code: e.code, message: format!("change {} ({op}): {}", index + 1, e.message) })?;
        }
        Ok(())
    }

    pub fn apply(&mut self, change: TreeChange) -> Result<(), TreeError> {
        match change {
            TreeChange::Create { temp_id, parent, title, short, long, links, items, sources_from } => {
                let title = check_title(&title)?;
                let short = check_short(&short)?;
                let parent = match parent.as_deref().map(str::trim).filter(|p| !p.is_empty() && *p != "null") {
                    Some(p) => {
                        let id = self.resolve(p);
                        Some(self.check_parent(None, &id)?.id)
                    }
                    None => None,
                };
                let sources = self.sources_with(&items, &sources_from)?;
                let Some(make) = self.new_id.as_mut() else { return Err(invalid("Nodes cannot be created here.".into())) };
                let id = make();
                if let Some(temp) = temp_id.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                    if self.temp_ids.contains_key(&temp) {
                        return Err(invalid(format!("temp_id `{temp}` is used twice.")));
                    }
                    self.temp_ids.insert(temp, id.clone());
                }
                let mut node = MemoryNode {
                    id: id.clone(),
                    workspace_id: self.workspace_id.clone(),
                    kind: NodeKind::Topic,
                    title: title.clone(),
                    short,
                    body: long.trim().to_string(),
                    entity_kind: None,
                    aliases: Vec::new(),
                    parent_id: parent,
                    sources: Vec::new(),
                    changes: 0,
                    deleted_at: None,
                    created_by: self.by,
                    created_at: self.now.clone(),
                    updated_at: self.now.clone(),
                };
                add_sources(&mut node, &sources);
                self.put(node);
                self.record(&id, ChangeOp::Create, None, |c| c.sources = sources);
                self.report.push(format!("created [{id}] {title}"));
                for link in links {
                    self.link(&id, &link.to, &link.label)?;
                }
            }
            TreeChange::Update { id, title, short, long, items, sources_from } => {
                let id = self.resolve(&id);
                let mut node = self.live_topic(&id)?;
                if title.is_none() && short.is_none() && long.is_none() && sources_from.is_empty() {
                    return Err(invalid("Give at least one of title, short, long.".into()));
                }
                let before = NodeState::of(&node);
                if let Some(title) = title {
                    node.title = check_title(&title)?;
                }
                if let Some(short) = short {
                    node.short = check_short(&short)?;
                }
                if let Some(long) = long {
                    node.body = long.trim().to_string();
                }
                let sources = self.sources_with(&items, &sources_from)?;
                let known = node.sources.len();
                add_sources(&mut node, &sources);
                // A source already there only moves to the end: that is no change.
                if NodeState::of(&node) == before && node.sources.len() == known {
                    self.notes.push(format!("[{id}] unchanged (same text)."));
                    return Ok(());
                }
                let title = node.title.clone();
                self.put(node);
                self.record(&id, ChangeOp::Edit, Some(before), |c| c.sources = sources);
                self.report.push(format!("updated [{id}] {title}"));
            }
            TreeChange::Move { id, parent } => {
                let id = self.resolve(&id);
                let mut node = self.live_topic(&id)?;
                let parent = match parent.as_deref().map(str::trim).filter(|p| !p.is_empty() && *p != "null") {
                    Some(p) => {
                        let p = self.resolve(p);
                        Some(self.check_parent(Some(&id), &p)?.id)
                    }
                    None => None,
                };
                if node.parent_id == parent {
                    self.notes.push(format!("[{id}] is already there."));
                    return Ok(());
                }
                let before = NodeState::of(&node);
                node.parent_id = parent.clone();
                let title = node.title.clone();
                self.put(node);
                self.record(&id, ChangeOp::Move, Some(before), |_| {});
                let place = parent.map(|p| format!("under [{p}]")).unwrap_or_else(|| "to the top level".into());
                self.report.push(format!("moved [{id}] {title} {place}"));
            }
            TreeChange::Delete { id, reason } => {
                let id = self.resolve(&id);
                let node = self.live_topic(&id)?;
                let reason = reason.trim().to_string();
                if reason.is_empty() {
                    return Err(invalid("Say why the node is deleted (`reason`).".into()));
                }
                // Its children go with it; restoring it brings them back.
                let mut pending = vec![(node, reason.clone())];
                let mut count = 0;
                while let Some((mut current, why)) = pending.pop() {
                    for child in self.children(Some(&current.id)).into_iter().filter(|c| c.deleted_at.is_none()) {
                        pending.push((child, format!("its parent “{}” was deleted: {reason}", current.title)));
                    }
                    let before = NodeState::of(&current);
                    current.deleted_at = Some(self.now.clone());
                    let node_id = current.id.clone();
                    self.put(current);
                    self.record(&node_id, ChangeOp::Delete, Some(before), |c| c.reason = why);
                    count += 1;
                }
                let title = self.node(&id).map(|n| n.title).unwrap_or_default();
                let with = if count > 1 { format!(" with {} children", count - 1) } else { String::new() };
                self.report.push(format!("deleted [{id}] {title}{with}"));
            }
            TreeChange::Restore { id } => {
                let id = self.resolve(&id);
                let node = self
                    .node(&id)
                    .filter(|n| n.kind == NodeKind::Topic)
                    .ok_or_else(|| not_found(format!("No node of the tree has the id [{id}].")))?;
                let Some(stamp) = node.deleted_at.clone() else {
                    self.notes.push(format!("[{id}] is not deleted."));
                    return Ok(());
                };
                if let Some(parent) = &node.parent_id {
                    if !self.node(parent).is_some_and(|p| p.is_live_topic()) {
                        return Err(invalid(format!("Its parent [{parent}] is deleted: restore the parent first.")));
                    }
                }
                // Children deleted with it come back with it.
                let mut pending = vec![node];
                while let Some(mut current) = pending.pop() {
                    for child in self.children(Some(&current.id)) {
                        if child.deleted_at.as_ref() == Some(&stamp) {
                            pending.push(child);
                        }
                    }
                    let before = NodeState::of(&current);
                    current.deleted_at = None;
                    let node_id = current.id.clone();
                    self.put(current);
                    self.record(&node_id, ChangeOp::Restore, Some(before), |_| {});
                }
                let title = self.node(&id).map(|n| n.title).unwrap_or_default();
                self.report.push(format!("restored [{id}] {title}"));
            }
            TreeChange::Link { from, to, label } => {
                let (from, to) = (self.resolve(&from), self.resolve(&to));
                self.link(&from, &to, &label)?;
            }
            TreeChange::Unlink { from, to } => {
                let (from, to) = (self.resolve(&from), self.resolve(&to));
                let found = [edge_id(&from, EdgeKind::Related, &to), edge_id(&to, EdgeKind::Related, &from)]
                    .into_iter()
                    .find_map(|id| self.edge(&id).filter(|e| e.status != EdgeStatus::Rejected));
                let Some(edge) = found else {
                    self.notes.push(format!("No link between [{from}] and [{to}]."));
                    return Ok(());
                };
                if edge.created_by == MemoryAuthor::User && self.by != MemoryAuthor::User {
                    self.notes.push(format!("The link between [{from}] and [{to}] was made by the user: kept."));
                    return Ok(());
                }
                let (holder, other) = self.holder(&edge.from, &edge.to)?;
                self.put_edge(edge.id.clone(), None);
                let label = edge.label.clone();
                self.record(&holder, ChangeOp::Unlink, None, |c| {
                    c.target = Some(other);
                    c.label = label;
                });
                self.report.push(format!("unlinked [{from}] and [{to}]"));
            }
        }
        Ok(())
    }

    /// The end of a link whose history records it (the tree node), and the other end.
    fn holder(&mut self, from: &str, to: &str) -> Result<(String, String), TreeError> {
        let (holder, other) = match self.node(from) {
            Some(node) if node.kind == NodeKind::Topic => (node, to.to_string()),
            _ => (self.node(to).ok_or_else(|| not_found(format!("No node has the id [{to}].")))?, from.to_string()),
        };
        let id = holder.id.clone();
        self.put(holder);
        Ok((id, other))
    }

    fn link(&mut self, from: &str, to: &str, label: &str) -> Result<(), TreeError> {
        if from == to {
            return Err(invalid("A node cannot be linked to itself.".into()));
        }
        let end = |tx: &Self, id: &str| -> Result<MemoryNode, TreeError> {
            match tx.node(id) {
                Some(n) if n.kind == NodeKind::Topic => tx.live_topic(id),
                Some(n) if n.kind == NodeKind::Entity => Ok(n),
                Some(_) => Err(invalid(format!("[{id}] is a profile fact: it cannot be linked."))),
                None => Err(not_found(format!("No node or lexicon entry has the id [{id}]."))),
            }
        };
        let (a, b) = (end(self, from)?, end(self, to)?);
        if a.kind != NodeKind::Topic && b.kind != NodeKind::Topic {
            return Err(invalid("One end of a link must be a node of the tree.".into()));
        }
        let label: String = label.trim().chars().take(80).collect();
        // A link the other way round is the same link.
        let reverse = self.edge(&edge_id(to, EdgeKind::Related, from));
        let (id, existing) = match reverse {
            Some(edge) => (edge.id.clone(), Some(edge)),
            None => {
                let id = edge_id(from, EdgeKind::Related, to);
                let existing = self.edge(&id);
                (id, existing)
            }
        };
        if let Some(edge) = &existing {
            if edge.status == EdgeStatus::Rejected && self.by != MemoryAuthor::User {
                self.notes.push(format!("The user removed the link between [{from}] and [{to}]: not added again."));
                return Ok(());
            }
            if edge.status == EdgeStatus::Active && edge.label == label {
                return Ok(());
            }
        }
        let edge = MemoryEdge {
            id: id.clone(),
            workspace_id: self.workspace_id.clone(),
            from: existing.as_ref().map(|e| e.from.clone()).unwrap_or_else(|| from.into()),
            to: existing.as_ref().map(|e| e.to.clone()).unwrap_or_else(|| to.into()),
            kind: EdgeKind::Related,
            label: label.clone(),
            confidence: 1.0,
            status: EdgeStatus::Active,
            created_by: self.by,
            created_at: existing.as_ref().map(|e| e.created_at.clone()).unwrap_or_else(|| self.now.clone()),
            updated_at: self.now.clone(),
        };
        let (holder, other) = self.holder(&edge.from, &edge.to)?;
        self.put_edge(id, Some(edge));
        self.record(&holder, ChangeOp::Link, None, |c| {
            c.target = Some(other);
            c.label = label;
        });
        self.report.push(format!("linked [{from}] to [{to}]"));
        Ok(())
    }

    /// The events and writes of the changes, in the order they were made.
    pub fn finish(self) -> (Vec<DomainEvent>, Vec<Write>) {
        let mut nodes = self.nodes;
        let mut events: Vec<DomainEvent> =
            self.node_order.iter().filter_map(|id| nodes.remove(id)).map(|node| DomainEvent::MemoryNodeUpserted { node }).collect();
        let mut edges = self.edges;
        for id in &self.edge_order {
            match edges.remove(id).flatten() {
                Some(edge) => events.push(DomainEvent::MemoryEdgeUpserted { edge }),
                None => events.push(DomainEvent::MemoryEdgeRemoved { workspace_id: self.workspace_id.clone(), edge_id: id.clone() }),
            }
        }
        let writes = self.history.into_iter().map(Write::RecordMemoryChange).collect();
        (events, writes)
    }

    /// Whether anything is to be written.
    pub fn is_empty(&self) -> bool {
        self.history.is_empty()
    }
}

fn check_title(title: &str) -> Result<String, TreeError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(invalid("The title is empty.".into()));
    }
    let count = title.chars().count();
    if count > MAX_TITLE_CHARS {
        return Err(invalid(format!("The title has {count} characters; the limit is {MAX_TITLE_CHARS}.")));
    }
    Ok(title.to_string())
}

fn check_short(short: &str) -> Result<String, TreeError> {
    let short = short.trim();
    if short.is_empty() {
        return Err(invalid("The short description is empty: say in a sentence or two what the node is about.".into()));
    }
    let count = short.chars().count();
    if count > MAX_SHORT_CHARS {
        return Err(invalid(format!(
            "The short description has {count} characters; the limit is {MAX_SHORT_CHARS}, spaces included. Shorten it: put the details in the long description or in child nodes."
        )));
    }
    Ok(short.to_string())
}

/// Adds sources to a node, once each, keeping the latest `MAX_NODE_SOURCES`.
pub fn add_sources(node: &mut MemoryNode, sources: &[SourceRef]) {
    for source in sources {
        node.sources.retain(|s| s.key() != source.key());
        node.sources.push(source.clone());
    }
    let extra = node.sources.len().saturating_sub(MAX_NODE_SOURCES);
    node.sources.drain(..extra);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemoryModel;

    const NOW: &str = "2026-12-09T10:00:00Z";

    fn tx(m: &MemoryModel) -> TreeTx<'_, MemoryModel> {
        let mut n = 0;
        TreeTx::new(m, "w", MemoryAuthor::Ingest, NOW).with_ids(move || {
            n += 1;
            format!("n{n}")
        })
    }

    fn apply(m: &mut MemoryModel, changes: serde_json::Value) -> Result<Vec<String>, TreeError> {
        let changes: Vec<TreeChange> = serde_json::from_value(changes).unwrap();
        let (events, writes, report) = {
            let mut t = tx(m);
            t.apply_all(changes)?;
            let report = t.report.clone();
            let (events, writes) = t.finish();
            (events, writes, report)
        };
        for e in &events {
            m.apply(e);
        }
        for w in &writes {
            m.write(w);
        }
        Ok(report)
    }

    #[test]
    fn a_list_of_changes_uses_temporary_ids_and_is_all_or_nothing() {
        let mut m = MemoryModel::default();
        apply(
            &mut m,
            serde_json::json!([
                { "op": "create", "temp_id": "a", "title": "Clients", "short": "Nos clients" },
                { "op": "create", "temp_id": "b", "parent": "a", "title": "Arcadia", "short": "Client depuis 2019", "links": [] },
                { "op": "link", "from": "b", "to": "a", "label": "voir" },
            ]),
        )
        .unwrap();
        assert_eq!(m.memory_node("n2").unwrap().parent_id.as_deref(), Some("n1"));
        assert_eq!(m.memory_node("n2").unwrap().changes, 2, "created, then linked");
        // A refused change refuses the whole list.
        let long = "x".repeat(MAX_SHORT_CHARS + 1);
        let refused = apply(
            &mut m,
            serde_json::json!([
                { "op": "update", "id": "n1", "title": "Clients et prospects" },
                { "op": "update", "id": "n2", "short": long },
            ]),
        );
        let error = refused.unwrap_err();
        assert!(error.message.starts_with("change 2 (update)") && error.message.contains("1025"), "{}", error.message);
        assert_eq!(m.memory_node("n1").unwrap().title, "Clients");
        // A node cannot go under its own child.
        let cycle = apply(&mut m, serde_json::json!([{ "op": "move", "id": "n1", "parent": "n2" }]));
        assert!(cycle.unwrap_err().message.contains("cannot be filed under itself"));
    }

    #[test]
    fn a_merge_keeps_the_sources_and_the_consolidation_does_not_count_as_pending() {
        let mut m = MemoryModel::default();
        apply(&mut m, serde_json::json!([{ "op": "create", "title": "Arcadia", "short": "Client" }, { "op": "create", "title": "Arcadia SA", "short": "Doublon" }])).unwrap();
        let mut twin = m.memory_node("n2").unwrap();
        twin.sources = vec![SourceRef { kind: "email".into(), reference: "m7".into(), url: None, thread_key: None }];
        m.memory_nodes.insert("n2".into(), twin);
        let changes: Vec<TreeChange> = serde_json::from_value(serde_json::json!([{ "op": "update", "id": "n1", "sources_from": ["n2"] }])).unwrap();
        let mut t = TreeTx::new(&m, "w", MemoryAuthor::Consolidation, NOW);
        t.apply_all(changes).unwrap();
        let (events, writes) = t.finish();
        for e in &events {
            m.apply(e);
        }
        for w in &writes {
            m.write(w);
        }
        let kept = m.memory_node("n1").unwrap();
        assert_eq!(kept.sources.iter().map(|s| s.reference.as_str()).collect::<Vec<_>>(), vec!["m7"]);
        assert_eq!(kept.changes, 1, "only the creation waits for the consolidation");
        assert_eq!(m.memory_history.last().unwrap().by, MemoryAuthor::Consolidation);
    }

    #[test]
    fn deleting_hides_the_children_and_restoring_brings_them_back() {
        let mut m = MemoryModel::default();
        apply(
            &mut m,
            serde_json::json!([
                { "op": "create", "temp_id": "a", "title": "Projets", "short": "Projets en cours" },
                { "op": "create", "parent": "a", "title": "Site web", "short": "Refonte" },
            ]),
        )
        .unwrap();
        assert!(apply(&mut m, serde_json::json!([{ "op": "delete", "id": "n1" }])).is_err(), "a reason is required");
        apply(&mut m, serde_json::json!([{ "op": "delete", "id": "n1", "reason": "doublon" }])).unwrap();
        assert!(m.memory_node("n2").unwrap().deleted_at.is_some());
        assert!(apply(&mut m, serde_json::json!([{ "op": "update", "id": "n2", "short": "x" }])).is_err());
        apply(&mut m, serde_json::json!([{ "op": "restore", "id": "n1" }])).unwrap();
        assert!(m.memory_node("n2").unwrap().deleted_at.is_none());
        let history = m.memory_history.iter().filter(|c| c.node_id == "n2").map(|c| c.op).collect::<Vec<_>>();
        assert_eq!(history, vec![ChangeOp::Create, ChangeOp::Delete, ChangeOp::Restore]);
    }
}
