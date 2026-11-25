//! Reading the memory without AI: lexicon matching, full-text search, the graph's
//! neighbours, and the small packet of pointers given to the AI before it starts.

use crate::store::Store;
use beseem_core::decide::ReadModel;
use beseem_core::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Size of the context packet put in a prompt (about 1 500 tokens).
pub const PACKET_CHARS: usize = 6000;
/// Size of the profile put in every prompt.
pub const PROFILE_CHARS: usize = 3000;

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

fn live(edge: &MemoryEdge) -> bool {
    edge.status == EdgeStatus::Active && edge.valid_until.is_none()
}

/// Topics an entry is filed under.
pub fn topics_of(store: &Store, entry_id: &str) -> Vec<String> {
    store
        .memory_edges(entry_id)
        .into_iter()
        .filter(|e| e.kind == EdgeKind::About && e.from == entry_id && live(e))
        .map(|e| e.to)
        .collect()
}

/// Entries filed under a topic, newest first.
pub fn entries_of(store: &Store, topic_id: &str, limit: usize) -> Vec<MemoryNode> {
    let mut entries: Vec<MemoryNode> = store
        .memory_edges(topic_id)
        .into_iter()
        .filter(|e| e.kind == EdgeKind::About && e.to == topic_id && live(e))
        .filter_map(|e| store.memory_node(&e.from))
        .collect();
    entries.sort_by_key(|e| std::cmp::Reverse(date_of(e)));
    entries.truncate(limit);
    entries
}

pub fn date_of(node: &MemoryNode) -> String {
    node.occurred_at.clone().unwrap_or_else(|| node.created_at.clone())
}

fn cut(text: &str, max: usize) -> String {
    let text = text.trim().replace('\n', " · ");
    if text.chars().count() <= max {
        return text;
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Topics related to entities: through the entries that involve them.
fn topics_around(store: &Store, entity_id: &str) -> Vec<String> {
    let mut topics = Vec::new();
    for edge in store.memory_edges(entity_id) {
        if edge.to == entity_id && live(&edge) && matches!(edge.kind, EdgeKind::Involves | EdgeKind::RefersTo) {
            topics.extend(topics_of(store, &edge.from));
        }
    }
    topics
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

/// What the memory knows about `text`, as a small packet of pointers: topic summaries,
/// lexicon entries, recent entries, and titles of related elements with their ids.
pub fn context_packet(store: &Store, workspace_id: &str, text: &str, budget: usize) -> String {
    let mut score: HashMap<String, f32> = HashMap::new();
    let mut bump = |id: &str, by: f32| *score.entry(id.to_string()).or_default() += by;

    let entities = match_entities(store, workspace_id, text);
    for id in &entities {
        bump(id, 1.0);
        for topic in topics_around(store, id) {
            bump(&topic, 0.6);
        }
    }
    if let Some(query) = fts_query(text) {
        for (i, hit) in store.memory_search(workspace_id, &query, &[], 12).into_iter().enumerate() {
            bump(&hit.node_id, 0.5 / (1.0 + i as f32));
            if let Some(node) = store.memory_node(&hit.node_id) {
                if node.kind == NodeKind::Entry {
                    for topic in topics_of(store, &node.id) {
                        bump(&topic, 0.3 / (1.0 + i as f32));
                    }
                }
            }
        }
    }
    let mut ranked: Vec<(String, f32)> = score.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let nodes: Vec<MemoryNode> = ranked.iter().filter_map(|(id, _)| store.memory_node(id)).filter(|n| n.workspace_id == workspace_id).collect();

    let topics: Vec<&MemoryNode> = nodes.iter().filter(|n| n.kind == NodeKind::Topic).take(3).collect();
    let people: Vec<&MemoryNode> = nodes.iter().filter(|n| n.kind == NodeKind::Entity).take(8).collect();
    let mut entries: Vec<MemoryNode> = nodes.iter().filter(|n| n.kind == NodeKind::Entry).take(3).cloned().collect();
    for topic in &topics {
        for entry in entries_of(store, &topic.id, 3) {
            if !entries.iter().any(|e| e.id == entry.id) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by_key(|e| std::cmp::Reverse(date_of(e)));
    entries.truncate(6);

    let shown: HashSet<String> =
        topics.iter().map(|n| n.id.clone()).chain(people.iter().map(|n| n.id.clone())).chain(entries.iter().map(|n| n.id.clone())).collect();
    let mut related: Vec<String> = Vec::new();
    for topic in &topics {
        for edge in store.memory_edges(&topic.id) {
            if !live(&edge) || edge.kind == EdgeKind::About {
                continue;
            }
            let other = if edge.from == topic.id { &edge.to } else { &edge.from };
            if shown.contains(other) || related.iter().any(|r| r.contains(other.as_str())) {
                continue;
            }
            if let Some(node) = store.memory_node(other) {
                let label = if edge.label.is_empty() { edge.kind.as_str().replace('_', " ") } else { edge.label.clone() };
                related.push(format!("- {} [{}] ({} {})", cut(&node.title, 80), node.id, label, cut(&topic.title, 40)));
            }
        }
    }

    let mut sections: Vec<String> = Vec::new();
    if !topics.is_empty() {
        let lines: Vec<String> = topics
            .iter()
            .map(|t| {
                let summary = if t.body.is_empty() { String::new() } else { format!(": {}", cut(&t.body, 500)) };
                format!("- {} [{}]{summary}", t.title, t.id)
            })
            .collect();
        sections.push(format!("Topics:\n{}", lines.join("\n")));
    }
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
    if !entries.is_empty() {
        let lines: Vec<String> =
            entries.iter().map(|e| format!("- {} {} [{}]", date_of(e).get(..10).unwrap_or_default(), cut(&e.title, 200), e.id)).collect();
        sections.push(format!("Recent entries:\n{}", lines.join("\n")));
    }
    if !related.is_empty() {
        related.truncate(6);
        sections.push(format!("Related (titles only):\n{}", related.join("\n")));
    }
    let mut out = String::new();
    for section in sections {
        if out.len() + section.len() + 2 > budget {
            let room = budget.saturating_sub(out.len() + 2);
            if room > 200 {
                out.push_str(&cut(&section, room));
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

/// One element, short, with its links: what memory_get returns.
pub fn node_card(store: &Store, workspace_id: &str, id: &str) -> Option<Value> {
    let node = store.memory_node(id).filter(|n| n.workspace_id == workspace_id)?;
    let mut links: Vec<Value> = Vec::new();
    for edge in store.memory_edges(id).into_iter().filter(|e| e.status != EdgeStatus::Rejected).take(40) {
        let other_id = if edge.from == id { &edge.to } else { &edge.from };
        if let Some(other) = store.memory_node(other_id) {
            links.push(json!({
                "link": edge.kind, "direction": if edge.from == id { "to" } else { "from" }, "label": edge.label,
                "id": other.id, "kind": other.kind, "title": cut(&other.title, 120),
                "suggested": edge.status == EdgeStatus::Suggested, "outdated": edge.valid_until.is_some(),
            }));
        }
    }
    let mut card = json!({
        "id": node.id, "kind": node.kind, "title": node.title, "text": cut(&node.body, 2000),
        "date": node.occurred_at, "dates": node.dates, "source": node.source, "links": links,
    });
    if node.kind == NodeKind::Entity {
        card["entityKind"] = json!(node.entity_kind);
        card["aliases"] = json!(node.aliases);
    }
    if node.kind == NodeKind::Topic {
        let entries: Vec<Value> = entries_of(store, id, 15)
            .iter()
            .map(|e| json!({ "id": e.id, "date": date_of(e).get(..10).unwrap_or_default(), "summary": cut(&e.title, 200) }))
            .collect();
        card["entries"] = json!(entries);
    }
    Some(card)
}

/// Neighbours of an element, ranked by link weight, confidence and date.
pub fn neighbours(store: &Store, workspace_id: &str, id: &str, limit: usize) -> Vec<Value> {
    let mut found: Vec<(f32, MemoryNode, MemoryEdge)> = Vec::new();
    for edge in store.memory_edges(id).into_iter().filter(live) {
        let other_id = if edge.from == id { edge.to.clone() } else { edge.from.clone() };
        if let Some(other) = store.memory_node(&other_id).filter(|n| n.workspace_id == workspace_id) {
            found.push((edge.kind.weight() * edge.confidence, other, edge));
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(date_of(&b.1).cmp(&date_of(&a.1))));
    found
        .into_iter()
        .take(limit)
        .map(|(_, node, edge)| {
            json!({
                "link": edge.kind, "label": edge.label, "id": node.id, "kind": node.kind,
                "title": cut(&node.title, 160), "text": cut(&node.body, 300), "date": node.occurred_at,
            })
        })
        .collect()
}

/// Full-text and lexicon search: extracts, never whole documents.
pub fn search(store: &Store, workspace_id: &str, query: &str, limit: usize) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    for id in match_entities(store, workspace_id, query) {
        if let Some(node) = store.memory_node(&id) {
            seen.insert(id.clone());
            out.push(json!({ "id": id, "kind": node.kind, "title": node.title, "extract": cut(&node.body, 200) }));
        }
    }
    if let Some(fts) = fts_query(query) {
        for hit in store.memory_search(workspace_id, &fts, &[], limit as u32) {
            if !seen.insert(hit.node_id.clone()) {
                continue;
            }
            if let Some(node) = store.memory_node(&hit.node_id) {
                out.push(json!({
                    "id": node.id, "kind": node.kind, "title": cut(&node.title, 160),
                    "date": node.occurred_at, "extract": cut(&hit.snippet, 300),
                }));
            }
        }
    }
    out.truncate(limit);
    out
}
