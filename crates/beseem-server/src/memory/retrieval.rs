//! Reading the memory without AI: lexicon matching, the tree (folders and their
//! children), keyword search, one node in full, and the small packet of pointers given
//! to the AI before it starts. Outputs are compact text with ids.

use crate::store::Store;
use beseem_core::decide::ReadModel;
use beseem_core::*;
use std::collections::{HashMap, HashSet};

/// Size of the context packet put in a prompt (about 1 500 tokens).
pub const PACKET_CHARS: usize = 6000;
/// Size of the profile put in every prompt.
pub const PROFILE_CHARS: usize = 3000;
/// Search results per page.
pub const SEARCH_PAGE: usize = 20;
/// Deepest level a tree listing goes.
pub const MAX_TREE_DEPTH: usize = 5;
/// Longest tree listing; beyond, it is cut with a hint.
const TREE_CHARS: usize = 40_000;

const STOPWORDS: &[&str] = &[
    "les", "des", "une", "est", "pour", "dans", "par", "sur", "avec", "que", "qui", "pas", "plus", "nous", "vous", "ils", "elle",
    "aux", "ces", "ses", "son", "sont", "mais", "ou", "donc", "car", "cette", "tout", "tous", "bien", "fait", "faire", "merci",
    "bonjour", "cordialement", "the", "and", "for", "with", "that", "this", "from", "you", "are", "was", "have", "has", "not",
    "your", "our", "will", "can", "please", "thanks", "hello", "regards", "dear",
];

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '@' || c == '.' || c == '-' || c == '_'
}

/// Entities of the lexicon whose name or alias appears in `text` as whole words, with
/// the entities they are marked as the same as.
pub fn match_entities(store: &Store, workspace_id: &str, text: &str) -> Vec<String> {
    let haystack = normalize_name(text);
    let mut found: Vec<String> = Vec::new();
    for (alias, node_id) in store.memory_aliases(workspace_id) {
        if found.contains(&node_id) {
            continue;
        }
        let mut start = 0;
        while let Some(pos) = haystack[start..].find(&alias) {
            let at = start + pos;
            let before = haystack[..at].chars().next_back();
            let after = haystack[at + alias.len()..].chars().next();
            let bounded = |c: Option<char>| c.is_none_or(|c| !is_word_char(c) || c == '.');
            if bounded(before) && bounded(after) {
                found.push(node_id.clone());
                break;
            }
            start = at + alias.len().max(1);
        }
        if found.len() >= 30 {
            break;
        }
    }
    let mut with_same: Vec<String> = found.clone();
    for id in &found {
        for edge in store.memory_edges(id) {
            if edge.kind == EdgeKind::SameAs && edge.status == EdgeStatus::Active {
                let other = if &edge.from == id { edge.to } else { edge.from };
                if !with_same.contains(&other) {
                    with_same.push(other);
                }
            }
        }
    }
    with_same
}

/// An FTS5 query (OR of the meaningful words) from free text.
pub fn fts_query(text: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let words: Vec<String> = normalize_name(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !STOPWORDS.contains(w) && !w.chars().all(|c| c.is_ascii_digit() && w.len() < 4))
        .filter(|w| seen.insert(w.to_string()))
        .take(16)
        .map(|w| format!("\"{w}\""))
        .collect();
    (!words.is_empty()).then(|| words.join(" OR "))
}

/// An FTS5 query from keywords given by a model: any of them (OR). A keyword of several
/// words is a phrase; a single word also matches longer forms (plural, conjugation).
pub fn keywords_query(keywords: &[String]) -> Option<String> {
    let mut seen = HashSet::new();
    let terms: Vec<String> = keywords
        .iter()
        .filter_map(|k| {
            let words: Vec<String> = normalize_name(k).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
            if words.is_empty() || !seen.insert(words.join(" ")) {
                return None;
            }
            Some(match words.as_slice() {
                [word] if word.chars().count() >= 4 => format!("\"{word}\"*"),
                _ => format!("\"{}\"", words.join(" ")),
            })
        })
        .take(30)
        .collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

/// Ranked lists of ids merged into one (reciprocal rank fusion). Keyword search is the
/// only list today; a semantic ranker would add its own list here.
pub fn fuse(lists: &[Vec<String>]) -> Vec<String> {
    let mut score: HashMap<&str, f64> = HashMap::new();
    let mut first_seen: Vec<&str> = Vec::new();
    for list in lists {
        for (rank, id) in list.iter().enumerate() {
            if !score.contains_key(id.as_str()) {
                first_seen.push(id);
            }
            *score.entry(id).or_default() += 1.0 / (60.0 + rank as f64);
        }
    }
    first_seen.sort_by(|a, b| score[b].total_cmp(&score[a]));
    first_seen.into_iter().map(str::to_string).collect()
}

pub fn cut(text: &str, max: usize) -> String {
    let text = text.trim().replace('\n', " · ");
    if text.chars().count() <= max {
        return text;
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// A live node of the tree of this workspace.
fn live_topic(store: &Store, workspace_id: &str, id: &str) -> Option<MemoryNode> {
    store.memory_node(id).filter(|n| n.workspace_id == workspace_id && n.is_live_topic())
}

fn live_children(store: &Store, workspace_id: &str, parent: Option<&str>) -> Vec<MemoryNode> {
    store.memory_children(workspace_id, parent).into_iter().filter(|n| n.deleted_at.is_none()).collect()
}

/// Titles of a node's ancestors, from the top level down to its parent.
pub fn path(store: &Store, node: &MemoryNode) -> Vec<String> {
    let mut titles = Vec::new();
    let mut parent = node.parent_id.clone();
    while let Some(id) = parent {
        let Some(p) = store.memory_node(&id) else { break };
        titles.push(p.title.clone());
        parent = p.parent_id.clone();
        if titles.len() > 30 {
            break;
        }
    }
    titles.reverse();
    titles
}

pub fn path_text(store: &Store, node: &MemoryNode) -> String {
    let titles = path(store, node);
    if titles.is_empty() {
        "top level".into()
    } else {
        titles.join(" › ")
    }
}

/// "[id] title — short".
pub fn node_line(node: &MemoryNode) -> String {
    if node.short.is_empty() {
        format!("[{}] {}", node.id, node.title)
    } else {
        format!("[{}] {} — {}", node.id, node.title, node.short.trim().replace('\n', " "))
    }
}

fn push_branch(store: &Store, workspace_id: &str, node: &MemoryNode, indent: usize, depth: usize, out: &mut String) {
    let children = live_children(store, workspace_id, Some(&node.id));
    let more = if children.is_empty() || depth > 0 { String::new() } else { format!(" (+{} children)", children.len()) };
    out.push_str(&format!("{}- {}{more}{}\n", "  ".repeat(indent), node_line(node), links_brief(store, workspace_id, node)));
    if depth > 0 {
        for child in &children {
            if out.len() > TREE_CHARS {
                return;
            }
            push_branch(store, workspace_id, child, indent + 1, depth - 1, out);
        }
    }
}

/// Links a tree line shows, at most.
const LINE_LINKS: usize = 4;

/// A node's active links, briefly, for its tree line: " ↔ [id] Projets › Mock (tools); …".
fn links_brief(store: &Store, workspace_id: &str, node: &MemoryNode) -> String {
    let mut edges: Vec<MemoryEdge> = store.memory_edges(&node.id).into_iter().filter(|e| e.status == EdgeStatus::Active && e.kind == EdgeKind::Related).collect();
    edges.sort_by(|a, b| a.id.cmp(&b.id));
    let mut shown: Vec<String> = Vec::new();
    let mut count = 0;
    for edge in &edges {
        let other_id = if edge.from == node.id { &edge.to } else { &edge.from };
        let Some(other) = store.memory_node(other_id).filter(|n| n.workspace_id == workspace_id && n.deleted_at.is_none()) else { continue };
        count += 1;
        if shown.len() >= LINE_LINKS {
            continue;
        }
        let name = match other.kind {
            NodeKind::Topic => {
                let mut titles = path(store, &other);
                titles.push(other.title.clone());
                titles.join(" › ")
            }
            _ => format!("{} (lexicon)", other.title),
        };
        let label = if edge.label.is_empty() { String::new() } else { format!(" ({})", cut(&edge.label, 40)) };
        shown.push(format!("[{}] {name}{label}", other.id));
    }
    if shown.is_empty() {
        return String::new();
    }
    let more = if count > shown.len() { format!("; +{} more", count - shown.len()) } else { String::new() };
    format!(" ↔ {}{more}", shown.join("; "))
}

/// The tree as indented lines: from the top level when no id is given, else for each
/// node its path and its children, `depth` levels down.
pub fn render_tree(store: &Store, workspace_id: &str, ids: &[String], depth: usize) -> String {
    let depth = depth.clamp(1, MAX_TREE_DEPTH);
    let mut out = String::new();
    if ids.is_empty() {
        let roots = live_children(store, workspace_id, None);
        if roots.is_empty() {
            return "The tree is empty.".into();
        }
        for root in &roots {
            push_branch(store, workspace_id, root, 0, depth - 1, &mut out);
        }
    } else {
        for id in ids.iter().take(20) {
            let id = id.trim().trim_start_matches('[').trim_end_matches(']');
            match live_topic(store, workspace_id, id) {
                Some(node) => {
                    out.push_str(&format!("path: {}\n", path_text(store, &node)));
                    push_branch(store, workspace_id, &node, 0, depth, &mut out);
                }
                None => out.push_str(&format!("[{id}]: no such node in the tree.\n")),
            }
            out.push('\n');
        }
    }
    if out.len() > TREE_CHARS {
        let mut end = TREE_CHARS;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.push_str("\n… (cut: ask for specific ids or a smaller depth)");
    }
    out.trim_end().to_string()
}

/// Keyword search over the tree and the lexicon, one page of results.
pub fn search(store: &Store, workspace_id: &str, keywords: &[String], page: usize) -> String {
    let page = page.max(1);
    let Some(query) = keywords_query(keywords) else { return "Give at least one keyword.".into() };
    let wanted = page * SEARCH_PAGE + 1;
    let keyword_hits: Vec<String> =
        store.memory_search(workspace_id, &query, &[NodeKind::Topic, NodeKind::Entity], 0, wanted as u32).into_iter().map(|h| h.node_id).collect();
    let ranked = fuse(&[keyword_hits]);
    let start = (page - 1) * SEARCH_PAGE;
    if ranked.len() <= start {
        return if page == 1 { "Nothing matches.".into() } else { format!("No page {page}.") };
    }
    let mut out = format!("Results {}–{}:\n", start + 1, (start + SEARCH_PAGE).min(ranked.len()));
    for id in ranked.iter().skip(start).take(SEARCH_PAGE) {
        let Some(node) = store.memory_node(id) else { continue };
        if node.kind == NodeKind::Entity {
            let kind = node.entity_kind.map(|k| format!("{k:?}").to_lowercase()).unwrap_or_default();
            let note = if node.body.is_empty() { String::new() } else { format!(" — {}", cut(&node.body, 300)) };
            out.push_str(&format!("- [{}] {} ({kind}, lexicon){note}\n", node.id, node.title));
        } else {
            out.push_str(&format!("- {}\n  in: {}\n", node_line(&node), path_text(store, &node)));
        }
    }
    if ranked.len() > start + SEARCH_PAGE {
        out.push_str(&format!("More results: memory_search with page {}.", page + 1));
    }
    out.trim_end().to_string()
}

pub fn author(by: MemoryAuthor) -> &'static str {
    match by {
        MemoryAuthor::User => "the user",
        MemoryAuthor::Ai => "the AI of a view",
        MemoryAuthor::Ingest => "the ingestion agent",
        MemoryAuthor::Consolidation => "the consolidation",
    }
}

/// One element in full: what memory_get returns.
pub fn node_detail(store: &Store, workspace_id: &str, id: &str, with_deleted: bool) -> Option<String> {
    let id = id.trim().trim_start_matches('[').trim_end_matches(']');
    let node = store.memory_node(id).filter(|n| n.workspace_id == workspace_id)?;
    if node.deleted_at.is_some() && !with_deleted {
        return None;
    }
    let mut out = String::new();
    let links = links_text(store, workspace_id, &node);
    match node.kind {
        NodeKind::Fact => out.push_str(&format!("[{}] profile fact: {}\n", node.id, node.title)),
        NodeKind::Entity => {
            let kind = node.entity_kind.map(|k| format!("{k:?}").to_lowercase()).unwrap_or_default();
            out.push_str(&format!("[{}] {} ({kind}, lexicon)\n", node.id, node.title));
            if !node.aliases.is_empty() {
                out.push_str(&format!("also: {}\n", node.aliases.join(", ")));
            }
            if !node.body.is_empty() {
                out.push_str(&format!("note: {}\n", node.body));
            }
        }
        NodeKind::Topic => {
            out.push_str(&format!("[{}] {}\n", node.id, node.title));
            if let Some(at) = &node.deleted_at {
                out.push_str(&format!("DELETED on {at} (hidden; it can be restored)\n"));
            }
            out.push_str(&format!("in: {}\n", path_text(store, &node)));
            out.push_str(&format!(
                "updated: {} · created by {} on {} · {} changes since the last consolidation\n",
                node.updated_at,
                author(node.created_by),
                node.created_at,
                node.changes
            ));
            out.push_str(&format!("short: {}\n", node.short));
            if !node.body.is_empty() {
                out.push_str(&format!("long:\n{}\n", node.body.trim()));
            }
            let children = live_children(store, workspace_id, Some(&node.id));
            if !children.is_empty() {
                let list: Vec<String> = children.iter().take(100).map(|c| format!("[{}] {}", c.id, c.title)).collect();
                out.push_str(&format!("children ({}): {}\n", children.len(), list.join("; ")));
            }
            if !node.sources.is_empty() {
                let list: Vec<String> = node.sources.iter().rev().take(10).map(source_text).collect();
                out.push_str(&format!("sources (latest first, {} in all): {}\n", node.sources.len(), list.join("; ")));
            }
        }
    }
    if !links.is_empty() {
        out.push_str(&format!("links:\n{links}"));
    }
    Some(out.trim_end().to_string())
}

pub fn source_text(source: &SourceRef) -> String {
    let thread = source.thread_key.as_ref().map(|t| format!(" (thread {t})")).unwrap_or_default();
    format!("{} {}{thread}", source.kind, source.reference)
}

fn links_text(store: &Store, workspace_id: &str, node: &MemoryNode) -> String {
    let mut out = String::new();
    for edge in store.memory_edges(&node.id).into_iter().filter(|e| e.status != EdgeStatus::Rejected).take(60) {
        let other_id = if edge.from == node.id { &edge.to } else { &edge.from };
        let Some(other) = store.memory_node(other_id).filter(|n| n.workspace_id == workspace_id && n.deleted_at.is_none()) else { continue };
        let words = if edge.label.is_empty() { edge.kind.as_str().replace('_', " ") } else { edge.label.clone() };
        let direction = if edge.from == node.id { "→" } else { "←" };
        let suggested = if edge.status == EdgeStatus::Suggested { " (suggested, not confirmed)" } else { "" };
        let what = if other.kind == NodeKind::Entity { " (lexicon)" } else { "" };
        out.push_str(&format!("- {direction} {words}: [{}] {}{what}{suggested}\n", other.id, other.title));
    }
    out
}

/// The facts of the workspace's profile, as prompt lines.
pub fn profile(store: &Store, workspace_id: &str) -> String {
    let mut out = String::new();
    for fact in store.memory_nodes(workspace_id, NodeKind::Fact, 200).into_iter().rev() {
        let line = format!("- {} [{}]\n", cut(&fact.title, 300), fact.id);
        if out.len() + line.len() > PROFILE_CHARS {
            break;
        }
        out.push_str(&line);
    }
    out
}

/// What the memory knows about `text`, as a small packet of pointers: the top of the
/// tree, nodes matching its words, and lexicon entries it names, all with ids.
pub fn context_packet(store: &Store, workspace_id: &str, text: &str, budget: usize) -> String {
    let mut sections: Vec<String> = Vec::new();
    let roots = live_children(store, workspace_id, None);
    if !roots.is_empty() {
        let mut lines = String::new();
        for root in &roots {
            let line = format!("- [{}] {} — {}\n", root.id, root.title, cut(&root.short, 160));
            if lines.len() + line.len() > 1500 {
                lines.push_str(&format!("- … and {} more (memory_tree)\n", roots.len() - lines.lines().count()));
                break;
            }
            lines.push_str(&line);
        }
        sections.push(format!("Top of the tree:\n{}", lines.trim_end()));
    }
    if let Some(query) = fts_query(text) {
        let hits = store.memory_search(workspace_id, &query, &[NodeKind::Topic], 0, 8);
        let lines: Vec<String> = hits
            .iter()
            .filter_map(|h| live_topic(store, workspace_id, &h.node_id))
            .map(|n| format!("- [{}] {} — {} (in: {})", n.id, n.title, cut(&n.short, 300), path_text(store, &n)))
            .collect();
        if !lines.is_empty() {
            sections.push(format!("Nodes about this request:\n{}", lines.join("\n")));
        }
    }
    let people: Vec<MemoryNode> = match_entities(store, workspace_id, text)
        .into_iter()
        .filter_map(|id| store.memory_node(&id))
        .filter(|n| n.workspace_id == workspace_id && n.kind == NodeKind::Entity)
        .take(8)
        .collect();
    if !people.is_empty() {
        let lines: Vec<String> = people
            .iter()
            .map(|e| {
                let kind = e.entity_kind.map(|k| format!("{k:?}").to_lowercase()).unwrap_or_default();
                let aliases = if e.aliases.is_empty() { String::new() } else { format!("; also {}", cut(&e.aliases.join(", "), 80)) };
                let note = if e.body.is_empty() { String::new() } else { format!(": {}", cut(&e.body, 160)) };
                format!("- {} ({kind}) [{}]{note}{aliases}", e.title, e.id)
            })
            .collect();
        sections.push(format!("People, organizations and terms:\n{}", lines.join("\n")));
    }
    let mut out = String::new();
    for section in sections {
        if out.len() + section.len() + 2 > budget {
            let room = budget.saturating_sub(out.len() + 2);
            if room > 200 {
                out.push_str("\n\n");
                out.push_str(&section.chars().take(room).collect::<String>());
            }
            break;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&section);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_become_an_or_of_phrases_and_prefixes() {
        let query = keywords_query(&["Facture".into(), "avoir client".into(), "facture".into(), "  ".into(), "TVA".into()]).unwrap();
        assert_eq!(query, "\"facture\"* OR \"avoir client\" OR \"tva\"");
        assert!(keywords_query(&[]).is_none());
    }

    #[test]
    fn fused_lists_rank_ids_found_by_both_first() {
        let fused = fuse(&[vec!["a".into(), "b".into()], vec!["b".into(), "c".into()]]);
        assert_eq!(fused, vec!["b", "a", "c"]);
    }
}
