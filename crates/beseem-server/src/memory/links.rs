//! Finding the links the tree is missing, without AI: a node that names a subject of the
//! tree (a project, a client, a person's folder…) or a lexicon entry, but is neither
//! filed under it nor linked to it. The consolidation is given these candidates to
//! move, link or dismiss; the ingestion agent is told which subjects an item names.
//!
//! Names are matched as whole words on normalized text (lower case, accents folded),
//! token by token, so the whole tree is scanned in one pass.

use super::retrieval::cut;
use crate::store::Store;
use beseem_core::*;
use std::collections::{HashMap, HashSet};

/// Titles too generic to say what a node is about.
const GENERIC: &[&str] = &[
    "divers", "autre", "autres", "general", "generalites", "notes", "note", "projets", "projet", "clients", "client", "fournisseurs",
    "fournisseur", "admin", "administration", "administratif", "finance", "finances", "equipe", "team", "misc", "other", "others",
    "projects", "project", "customers", "suppliers", "documents", "document", "docs", "archives", "archive", "todo", "a faire", "idees",
    "ideas", "contacts", "personnes", "people", "outils", "tools", "reunions", "meetings", "emails", "email", "mails", "mail", "factures",
    "invoices", "suivi", "en cours", "informations", "information", "info", "infos", "questions", "taches", "tasks", "compta",
    "comptabilite", "accounting", "rh", "hr", "legal", "juridique", "perso", "personnel", "travail", "work", "inbox", "general notes",
    "contexte", "context", "historique", "history", "process", "processus", "procedures", "organisation", "organization", "planning",
];

/// Words a folder title often starts with, before the name that matters ("Projet Mock").
const PREFIXES: &[&str] = &["projet", "project", "client", "societe", "company", "fournisseur", "supplier", "dossier", "chantier"];

/// Most candidates listed for one target: a name found everywhere is listed in part.
const PER_TARGET: usize = 5;
/// Words of context around a match in the evidence.
const CONTEXT_WORDS: usize = 6;
/// Longest name looked for, in words (longer titles are never written verbatim).
const MAX_NAME_WORDS: usize = 5;

/// What a node may be linked to: a subject of the tree or a lexicon entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub id: String,
    pub title: String,
    /// "Projets › Mock" for a node, "lexicon, project" for an entry.
    pub place: String,
    pub entity: bool,
}

/// A link the tree may be missing: `node` names `target`.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub node_id: String,
    pub node_title: String,
    pub node_path: String,
    pub target: Target,
    /// Where the name was found: title, short or long.
    pub field: &'static str,
    /// The words around it.
    pub evidence: String,
}

fn tokens(text: &str) -> Vec<String> {
    normalize_name(text)
        .split(' ')
        .map(|t| t.trim_matches(|c| c == '.' || c == '-' || c == '_'))
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// A name worth looking for: at least 3 characters, not a generic word, not a number.
fn distinctive(name: &[String]) -> bool {
    let joined = name.join(" ");
    joined.chars().count() >= 3
        && name.len() <= MAX_NAME_WORDS
        && !GENERIC.contains(&joined.as_str())
        && !joined.chars().all(|c| c.is_ascii_digit() || c == ' ')
}

/// The workspace's tree, read once.
struct Tree {
    nodes: HashMap<String, MemoryNode>,
}

impl Tree {
    fn load(store: &Store, workspace_id: &str) -> Self {
        let nodes = store
            .memory_nodes(workspace_id, NodeKind::Topic, 1_000_000)
            .into_iter()
            .filter(|n| n.deleted_at.is_none())
            .map(|n| (n.id.clone(), n))
            .collect();
        Self { nodes }
    }

    /// Ids of a node's ancestors, its parent first.
    fn ancestors(&self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut parent = self.nodes.get(id).and_then(|n| n.parent_id.clone());
        while let Some(p) = parent {
            if out.contains(&p) || out.len() > 50 {
                break;
            }
            parent = self.nodes.get(&p).and_then(|n| n.parent_id.clone());
            out.push(p);
        }
        out
    }

    fn path(&self, id: &str) -> String {
        let mut titles: Vec<String> = self.ancestors(id).iter().filter_map(|a| self.nodes.get(a)).map(|n| n.title.clone()).collect();
        titles.reverse();
        if titles.is_empty() {
            "top level".into()
        } else {
            titles.join(" › ")
        }
    }

    /// The subjects of the tree: nodes just under a top-level area, and any deeper
    /// node that has children (top-level areas themselves are too broad).
    fn hubs(&self) -> Vec<&MemoryNode> {
        let with_children: HashSet<&str> = self.nodes.values().filter_map(|n| n.parent_id.as_deref()).collect();
        let mut hubs: Vec<&MemoryNode> = self
            .nodes
            .values()
            .filter(|n| match &n.parent_id {
                None => false,
                Some(p) => self.nodes.get(p).is_some_and(|p| p.parent_id.is_none()) || with_children.contains(n.id.as_str()),
            })
            .collect();
        hubs.sort_by(|a, b| a.id.cmp(&b.id));
        hubs
    }
}

/// The names looked for, indexed by their first word.
struct Names {
    targets: Vec<Target>,
    /// First word → (the name's words, its target).
    by_first: HashMap<String, Vec<(Vec<String>, usize)>>,
}

impl Names {
    fn build(store: &Store, workspace_id: &str, tree: &Tree) -> Self {
        let mut names = Names { targets: Vec::new(), by_first: HashMap::new() };
        for hub in tree.hubs() {
            let words = tokens(&hub.title);
            let mut variants = vec![words.clone()];
            if words.len() > 1 && PREFIXES.contains(&words[0].as_str()) {
                variants.push(words[1..].to_vec());
            }
            let place = format!("{} › {}", tree.path(&hub.id), hub.title);
            names.add(Target { id: hub.id.clone(), title: hub.title.clone(), place, entity: false }, variants);
        }
        let mut entities = store.memory_nodes(workspace_id, NodeKind::Entity, 100_000);
        entities.sort_by(|a, b| a.id.cmp(&b.id));
        for entity in entities {
            // Terms (acronyms, words of the trade) are named everywhere: no link to make.
            if entity.entity_kind == Some(EntityKind::Term) {
                continue;
            }
            let kind = entity.entity_kind.map(|k| format!("{k:?}").to_lowercase()).unwrap_or_else(|| "entry".into());
            let variants = std::iter::once(&entity.title).chain(&entity.aliases).map(|n| tokens(n)).collect();
            names.add(Target { id: entity.id.clone(), title: entity.title.clone(), place: format!("lexicon, {kind}"), entity: true }, variants);
        }
        names
    }

    fn add(&mut self, target: Target, variants: Vec<Vec<String>>) {
        let index = self.targets.len();
        let mut added = false;
        for words in variants {
            if !distinctive(&words) {
                continue;
            }
            let list = self.by_first.entry(words[0].clone()).or_default();
            if !list.iter().any(|(w, t)| *w == words && *t == index) {
                list.push((words, index));
                added = true;
            }
        }
        if added {
            self.targets.push(target);
        }
    }

    /// The targets named in `words`, each once, with where (the word index).
    fn find(&self, words: &[String]) -> Vec<(usize, usize, usize)> {
        let mut found: Vec<(usize, usize, usize)> = Vec::new();
        for (i, word) in words.iter().enumerate() {
            let Some(list) = self.by_first.get(word) else { continue };
            for (name, target) in list {
                if words.len() - i >= name.len() && words[i..i + name.len()] == name[..] && !found.iter().any(|(t, _, _)| t == target) {
                    found.push((*target, i, name.len()));
                }
            }
        }
        found
    }
}

fn evidence(words: &[String], at: usize, len: usize) -> String {
    let start = at.saturating_sub(CONTEXT_WORDS);
    let end = (at + len + CONTEXT_WORDS).min(words.len());
    let mut out = words[start..end].join(" ");
    if start > 0 {
        out = format!("…{out}");
    }
    if end < words.len() {
        out.push('…');
    }
    cut(&out, 160)
}

/// Every link the tree may be missing, best first (a name in a title before one in a
/// description). A pair is left out when the node is the target, one is filed under
/// the other, or any link joins them already — an active one, a suggestion, or a
/// dismissed one (never proposed again).
pub fn missing_links(store: &Store, workspace_id: &str) -> Vec<Candidate> {
    let tree = Tree::load(store, workspace_id);
    let names = Names::build(store, workspace_id, &tree);
    if names.targets.is_empty() {
        return Vec::new();
    }
    let pair = |a: &str, b: &str| if a < b { (a.to_string(), b.to_string()) } else { (b.to_string(), a.to_string()) };
    let edges = store.memory_all_edges(workspace_id, 10_000_000);
    let linked: HashSet<(String, String)> = edges.iter().map(|e| pair(&e.from, &e.to)).collect();
    let mut node_ids: Vec<&String> = tree.nodes.keys().collect();
    node_ids.sort();
    let mut out: Vec<(u8, Candidate)> = Vec::new();
    for id in node_ids {
        let node = &tree.nodes[id];
        let ancestors = tree.ancestors(id);
        let mut seen: HashSet<usize> = HashSet::new();
        let mut hits: Vec<(u8, usize, &'static str, String)> = Vec::new();
        for (rank, field, text) in [(0u8, "title", &node.title), (1, "short", &node.short), (2, "long", &node.body)] {
            if text.trim().is_empty() {
                continue;
            }
            let words = tokens(text);
            for (target, at, len) in names.find(&words) {
                if seen.insert(target) {
                    hits.push((rank, target, field, evidence(&words, at, len)));
                }
            }
        }
        // The subjects it names, and those it is already in: a lexicon entry linked
        // to one of them is covered.
        let mut around: Vec<String> = ancestors.clone();
        around.extend(hits.iter().map(|(_, t, _, _)| &names.targets[*t]).filter(|t| !t.entity).map(|t| t.id.clone()));
        for (rank, target_index, field, evidence) in hits {
            let target = &names.targets[target_index];
            if target.id == *id || linked.contains(&pair(id, &target.id)) {
                continue;
            }
            if target.entity {
                if around.iter().any(|a| linked.contains(&pair(a, &target.id))) {
                    continue;
                }
            } else if ancestors.contains(&target.id) || tree.ancestors(&target.id).contains(id) {
                continue;
            }
            out.push((
                rank,
                Candidate {
                    node_id: id.clone(),
                    node_title: node.title.clone(),
                    node_path: tree.path(id),
                    target: target.clone(),
                    field,
                    evidence,
                },
            ));
        }
    }
    out.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| a.target.id.cmp(&b.target.id)).then_with(|| a.node_id.cmp(&b.node_id)));
    let mut per_target: HashMap<String, usize> = HashMap::new();
    out.into_iter()
        .filter(|(_, c)| {
            let n = per_target.entry(c.target.id.clone()).or_default();
            *n += 1;
            *n <= PER_TARGET
        })
        .map(|(_, c)| c)
        .collect()
}

/// The candidates as prompt lines, at most `max`.
pub fn candidates_text(candidates: &[Candidate], max: usize) -> String {
    let mut lines: Vec<String> = candidates
        .iter()
        .take(max)
        .map(|c| {
            format!(
                "- [{}] {} (in: {}) → [{}] {} ({}) — its {}: “{}”",
                c.node_id, c.node_title, c.node_path, c.target.id, c.target.title, c.target.place, c.field, c.evidence
            )
        })
        .collect();
    if candidates.len() > max {
        lines.push(format!("… and {} more (they are listed again as you settle these).", candidates.len() - max));
    }
    lines.join("\n")
}

/// The subjects of the tree and the lexicon entries a text names (an item to file).
pub fn mentioned(store: &Store, workspace_id: &str, text: &str, max: usize) -> Vec<Target> {
    let tree = Tree::load(store, workspace_id);
    let names = Names::build(store, workspace_id, &tree);
    let mut found = names.find(&tokens(text));
    // Subjects of the tree first, in the order the text names them.
    found.sort_by_key(|(t, at, _)| (names.targets[*t].entity, *at));
    found.into_iter().take(max).map(|(t, _, _)| names.targets[t].clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_whole_words_of_normalized_text() {
        assert_eq!(tokens("Outils Atlassian (Mock). Équipe-"), vec!["outils", "atlassian", "mock", "equipe"]);
        assert!(distinctive(&tokens("Mock")));
        assert!(!distinctive(&tokens("Divers")));
        assert!(!distinctive(&tokens("AB")));
        assert!(!distinctive(&tokens("2026")));
    }
}
