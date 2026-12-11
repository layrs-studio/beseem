//! The memory of a workspace: facts (how the person works), entities (people,
//! organizations, projects, documents, terms: the lexicon) and a tree of nodes (what
//! was learnt, filed like folders), joined by links. An agent fills the tree from
//! what is ingested, retrieval reads it, and the user can correct everything.
//! Nothing crosses workspaces.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NodeKind {
    /// How the person works: preferences, habits, rules. Always given to the AI.
    Fact,
    /// A person, organization, project, document or term (the lexicon).
    Entity,
    /// A node of the tree: a subject, a folder of subjects, a piece of knowledge.
    Topic,
}

impl NodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Fact => "fact",
            NodeKind::Entity => "entity",
            NodeKind::Topic => "topic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EntityKind {
    Person,
    Organization,
    Project,
    /// An invoice, a contract, an order… usually known by its number.
    Document,
    /// An acronym or a word of the trade.
    Term,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MemoryAuthor {
    User,
    /// The AI of a view, in a conversation with the user.
    Ai,
    /// The ingestion agent, from content it was given.
    Ingest,
    /// The consolidation: the daily pass that reorganizes and improves the tree.
    Consolidation,
}

/// Where an ingested item comes from. The content itself stays at the source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourceRef {
    /// "email", "file", "note"…
    pub kind: String,
    /// Identifier at the source; ingesting the same reference again updates what it fed.
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub url: Option<String>,
    /// Conversation the item belongs to (an email thread).
    #[serde(default)]
    pub thread_key: Option<String>,
}

impl SourceRef {
    /// How a source is recognised when it comes again.
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.reference)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryNode {
    pub id: String,
    pub workspace_id: String,
    pub kind: NodeKind,
    /// Fact text, entity name or node title.
    pub title: String,
    /// Tree nodes: what the node is about, at most `MAX_SHORT_CHARS` (what lists show).
    #[serde(default)]
    pub short: String,
    /// Entity note; tree nodes: the detailed description.
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub entity_kind: Option<EntityKind>,
    /// Other names of an entity: acronyms, spellings, email addresses.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Tree nodes: the node it is filed under, like a folder (none = top level).
    #[serde(default)]
    pub parent_id: Option<String>,
    /// Tree nodes: the ingested items that fed it, latest last (at most `MAX_NODE_SOURCES`).
    #[serde(default)]
    pub sources: Vec<SourceRef>,
    /// Changes recorded since the last consolidation (kept apart, see `MemoryChange`).
    /// The consolidation's own changes are not counted: they are not for it to review.
    #[serde(default)]
    pub changes: u32,
    /// Deleted: hidden everywhere, kept with its history until a consolidation decides.
    #[serde(default)]
    pub deleted_at: Option<String>,
    pub created_by: MemoryAuthor,
    pub created_at: String,
    pub updated_at: String,
}

impl MemoryNode {
    /// A node of the tree that was not deleted.
    pub fn is_live_topic(&self) -> bool {
        self.kind == NodeKind::Topic && self.deleted_at.is_none()
    }
}

/// Longest short description of a tree node, in characters.
pub const MAX_SHORT_CHARS: usize = 1024;
/// Longest title of a tree node, in characters.
pub const MAX_TITLE_CHARS: usize = 200;
/// Sources remembered per tree node (the latest ones).
pub const MAX_NODE_SOURCES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EdgeKind {
    /// person → organization
    WorksFor,
    /// entity → entity
    PartOf,
    /// entity → entity: the same thing under two names
    SameAs,
    /// tree node → tree node or entity: a cross-reference, said by its label
    Related,
}

impl EdgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeKind::WorksFor => "works_for",
            EdgeKind::PartOf => "part_of",
            EdgeKind::SameAs => "same_as",
            EdgeKind::Related => "related",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EdgeStatus {
    Active,
    /// Proposed with medium confidence, or a possible duplicate: the user decides.
    Suggested,
    /// Refused by the user: kept so it is never proposed again.
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryEdge {
    pub id: String,
    pub workspace_id: String,
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    /// Free words that specify the link ("CFO of", "blocked by").
    #[serde(default)]
    pub label: String,
    pub confidence: f32,
    pub status: EdgeStatus,
    pub created_by: MemoryAuthor,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChangeOp {
    Create,
    Edit,
    Move,
    Delete,
    Restore,
    Link,
    Unlink,
    /// The node took in another one (`target`), deleted "merged into" it.
    Merge,
}

/// A tree node as it was before a change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NodeState {
    pub title: String,
    pub short: String,
    pub body: String,
    pub parent_id: Option<String>,
}

impl NodeState {
    pub fn of(node: &MemoryNode) -> Self {
        Self { title: node.title.clone(), short: node.short.clone(), body: node.body.clone(), parent_id: node.parent_id.clone() }
    }
}

/// One change of a tree node, kept until the next consolidation so it can see and undo it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryChange {
    pub workspace_id: String,
    pub node_id: String,
    pub at: String,
    pub by: MemoryAuthor,
    pub op: ChangeOp,
    /// The node before the change (none for a creation, a link or an unlink).
    #[serde(default)]
    pub before: Option<NodeState>,
    /// Link and unlink: the other end, and the words of the link.
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub label: String,
    /// Why, as the author said it (deletions).
    #[serde(default)]
    pub reason: String,
    /// The ingested items the change comes from.
    #[serde(default)]
    pub sources: Vec<SourceRef>,
}

/// Something to remember, given by a view's AI, a task or the user. The ingestion agent
/// reads all of it and files what matters in the tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct IngestRequest {
    pub content: String,
    #[serde(default)]
    pub source: Option<SourceRef>,
    #[serde(default)]
    pub occurred_at: Option<String>,
    /// A node of the tree the caller knows this belongs to.
    #[serde(default)]
    pub topic_id: Option<String>,
    /// Names of people, organizations… the caller knows are involved.
    #[serde(default)]
    pub entities: Vec<String>,
}

/// The ingestion agent's ongoing conversation in a workspace, resumed for cache hits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySession {
    pub account_id: String,
    pub model: String,
    pub session_id: String,
    pub turns: u32,
    /// Characters sent and read in the conversation so far (prompts and tool results).
    pub chars: u64,
    pub started_at: String,
}

/// One change of a node's history, as the memory page shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryHistoryEntry {
    pub change: MemoryChange,
    /// Already seen by the last consolidation (its own changes): not waiting for the next.
    pub reviewed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConsolidationStatus {
    Queued,
    Running,
    Done,
    Failed,
}

impl ConsolidationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ConsolidationStatus::Queued => "queued",
            ConsolidationStatus::Running => "running",
            ConsolidationStatus::Done => "done",
            ConsolidationStatus::Failed => "failed",
        }
    }

    /// Queued or running.
    pub fn is_active(self) -> bool {
        matches!(self, ConsolidationStatus::Queued | ConsolidationStatus::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConsolidationTrigger {
    /// The daily pass, when something changed since the last one.
    Daily,
    /// Asked by the user.
    Manual,
}

/// One consolidation of a workspace's tree: the balanced model goes back over what
/// changed since the last one and reorganizes, merges, restructures and improves it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryConsolidation {
    pub id: String,
    pub workspace_id: String,
    pub status: ConsolidationStatus,
    pub trigger: ConsolidationTrigger,
    pub queued_at: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    /// The model that did it.
    #[serde(default)]
    pub model: String,
    /// What it did, in its own words (one line).
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
    /// Changes it was given to review.
    #[serde(default)]
    pub reviewed: u32,
    /// Changes it made.
    #[serde(default)]
    pub changed: u32,
    /// Deleted nodes it brought back.
    #[serde(default)]
    pub restored: u32,
    /// Deleted nodes removed for good once it confirmed them.
    #[serde(default)]
    pub purged: u32,
    #[serde(default)]
    pub duration_ms: u32,
    /// The last change of the history it was given (the review stops there).
    #[serde(default)]
    #[ts(type = "number")]
    pub through_seq: i64,
    /// Steps (model turns) it took so far: the page shows its progress.
    #[serde(default)]
    pub turns: u32,
    /// What it said at the end of its last step (one line).
    #[serde(default)]
    pub step: String,
    /// It stopped at the safety limits (steps or time) without saying it was done.
    #[serde(default)]
    pub capped: bool,
    /// It goes over the whole tree, not only what changed (asked by the user).
    #[serde(default)]
    pub full: bool,
}

/// One id per (from, kind, to): a link proposed twice is the same link.
pub fn edge_id(from: &str, kind: EdgeKind, to: &str) -> String {
    format!("{from}__{}__{to}", kind.as_str())
}

/// Lower case, accents and punctuation removed: how names and aliases are compared.
pub fn normalize_name(value: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in value.trim().chars() {
        let c = fold_accent(c.to_lowercase().next().unwrap_or(c));
        if c.is_alphanumeric() || c == '@' || c == '.' || c == '-' || c == '_' {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        } else {
            space = true;
        }
    }
    out.trim_matches(|c| c == '.' || c == '-').to_string()
}

fn fold_accent(c: char) -> char {
    match c {
        'à' | 'â' | 'ä' | 'á' | 'ã' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' | 'í' => 'i',
        'ô' | 'ö' | 'ó' | 'õ' => 'o',
        'ù' | 'û' | 'ü' | 'ú' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        'ÿ' => 'y',
        'œ' => 'o',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_compare_without_case_accents_or_punctuation() {
        assert_eq!(normalize_name("  Jean-Pierre  MARTIN "), "jean-pierre martin");
        assert_eq!(normalize_name("Société Générale"), "societe generale");
        assert_eq!(normalize_name("JPM."), "jpm");
        assert_eq!(normalize_name("jp.martin@arcadia.fr"), "jp.martin@arcadia.fr");
    }
}
