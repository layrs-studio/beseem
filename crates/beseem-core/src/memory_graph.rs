//! The memory of a workspace: a graph of facts (how the person works), entities
//! (people, organizations, projects, documents, terms), topics and entries (what was
//! ingested), joined by typed links. Ingestion fills it, retrieval reads it, and the
//! user can correct everything. Nothing crosses workspaces.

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
    /// A subject that groups entries, with a living summary.
    Topic,
    /// Something that was ingested: its summary, facts and dates.
    Entry,
}

impl NodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Fact => "fact",
            NodeKind::Entity => "entity",
            NodeKind::Topic => "topic",
            NodeKind::Entry => "entry",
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
    /// The ingestion model, from content it was given.
    Ingest,
}

/// Where an entry comes from. The content itself stays at the source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourceRef {
    /// "email", "file", "note"…
    pub kind: String,
    /// Identifier at the source; ingesting the same reference again updates the entry.
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub url: Option<String>,
    /// Conversation the item belongs to (an email thread): entries of one thread are chained.
    #[serde(default)]
    pub thread_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DatedItem {
    pub what: String,
    /// "2026-11-28" (or a date and time).
    pub when: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryNode {
    pub id: String,
    pub workspace_id: String,
    pub kind: NodeKind,
    /// Fact text, entity name, topic title or entry summary.
    pub title: String,
    /// Entity note, topic summary, entry facts (one per line).
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub entity_kind: Option<EntityKind>,
    /// Other names of an entity: acronyms, spellings, email addresses.
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub source: Option<SourceRef>,
    #[serde(default)]
    pub occurred_at: Option<String>,
    #[serde(default)]
    pub dates: Vec<DatedItem>,
    /// Topics: new entries arrived since the summary was written.
    #[serde(default)]
    pub summary_pending: bool,
    pub created_by: MemoryAuthor,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EdgeKind {
    /// entry → topic
    About,
    /// entry → entity: mentions, concerns
    Involves,
    /// entry → entity: cites (invoice 2024-118)
    RefersTo,
    /// person → organization
    WorksFor,
    /// topic → topic, entity → entity
    PartOf,
    /// entry → entry: follow-up, reply
    Follows,
    /// topic → topic: blocked by
    DependsOn,
    /// entry → entry: replaces information that became wrong
    Supersedes,
    /// entity → entity: the same thing under two names
    SameAs,
}

impl EdgeKind {
    pub const ALL: [EdgeKind; 9] = [
        EdgeKind::About,
        EdgeKind::Involves,
        EdgeKind::RefersTo,
        EdgeKind::WorksFor,
        EdgeKind::PartOf,
        EdgeKind::Follows,
        EdgeKind::DependsOn,
        EdgeKind::Supersedes,
        EdgeKind::SameAs,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EdgeKind::About => "about",
            EdgeKind::Involves => "involves",
            EdgeKind::RefersTo => "refers_to",
            EdgeKind::WorksFor => "works_for",
            EdgeKind::PartOf => "part_of",
            EdgeKind::Follows => "follows",
            EdgeKind::DependsOn => "depends_on",
            EdgeKind::Supersedes => "supersedes",
            EdgeKind::SameAs => "same_as",
        }
    }

    /// How much a link counts when ranking what to give the AI.
    pub fn weight(self) -> f32 {
        match self {
            EdgeKind::About | EdgeKind::RefersTo | EdgeKind::SameAs => 1.0,
            EdgeKind::Follows | EdgeKind::DependsOn | EdgeKind::Supersedes => 0.8,
            EdgeKind::WorksFor | EdgeKind::PartOf => 0.7,
            EdgeKind::Involves => 0.5,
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
    /// Free words that specify the link ("CFO of").
    #[serde(default)]
    pub label: String,
    pub confidence: f32,
    pub status: EdgeStatus,
    /// The entry that justifies it.
    #[serde(default)]
    pub source_entry: Option<String>,
    pub created_by: MemoryAuthor,
    /// Set when the information was replaced: kept for history, left out of retrieval.
    #[serde(default)]
    pub valid_until: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Something to remember, given by a view's AI, a task or the user. The caller chooses
/// what is worth keeping and trims it; ingestion summarizes it and files it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct IngestRequest {
    pub content: String,
    #[serde(default)]
    pub source: Option<SourceRef>,
    #[serde(default)]
    pub occurred_at: Option<String>,
    /// A topic the caller knows this belongs to.
    #[serde(default)]
    pub topic_id: Option<String>,
    /// Names of people, organizations… the caller knows are involved.
    #[serde(default)]
    pub entities: Vec<String>,
}

/// Content longer than this is cut: the caller is expected to trim it.
pub const MAX_INGEST_CHARS: usize = 8000;
/// Ingestions a workspace may run per day.
pub const MAX_INGESTS_PER_DAY: u32 = 500;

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
