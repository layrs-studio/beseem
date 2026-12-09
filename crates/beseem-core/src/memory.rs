//! An in-memory read model that applies events: reference implementation of the
//! projection rules, used by tests of the decision step.

use crate::decide::{ReadModel, Write};
use crate::entities::*;
use crate::events::DomainEvent;
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct MemoryModel {
    pub workspaces: HashMap<String, Workspace>,
    pub views: HashMap<String, View>,
    pub runs: HashMap<String, Run>,
    pub accounts: HashMap<String, Account>,
    pub versions: HashMap<(String, u32), ViewVersion>,
    pub items: HashMap<String, Item>,
    pub memory_nodes: HashMap<String, crate::memory_graph::MemoryNode>,
    pub memory_edges: HashMap<String, crate::memory_graph::MemoryEdge>,
    pub memory_history: Vec<crate::memory_graph::MemoryChange>,
    pub connectors: HashMap<String, crate::connectors::Connector>,
}

impl MemoryModel {
    pub fn apply(&mut self, event: &DomainEvent) {
        match event {
            DomainEvent::WorkspaceUpserted { workspace } => {
                self.workspaces.insert(workspace.id.clone(), workspace.clone());
            }
            DomainEvent::AccountUpserted { account } => {
                self.accounts.insert(account.id.clone(), account.clone());
            }
            DomainEvent::AccountRemoved { account_id } => {
                self.accounts.remove(account_id);
            }
            DomainEvent::ConnectorUpserted { connector } => {
                self.connectors.insert(connector.id.clone(), connector.clone());
            }
            DomainEvent::ConnectorRemoved { connector_id } => {
                self.connectors.remove(connector_id);
            }
            DomainEvent::ViewUpserted { view } => {
                self.views.insert(view.id.clone(), view.clone());
            }
            DomainEvent::RunUpserted { run } => {
                self.runs.insert(run.id.clone(), run.clone());
            }
            DomainEvent::ItemUpserted { item } => {
                self.items.insert(item.id.clone(), item.clone());
            }
            DomainEvent::MemoryNodeUpserted { node } => {
                self.memory_nodes.insert(node.id.clone(), node.clone());
            }
            DomainEvent::MemoryNodeRemoved { node_id, .. } => {
                self.memory_nodes.remove(node_id);
            }
            DomainEvent::MemoryEdgeUpserted { edge } => {
                self.memory_edges.insert(edge.id.clone(), edge.clone());
            }
            DomainEvent::MemoryEdgeRemoved { edge_id, .. } => {
                self.memory_edges.remove(edge_id);
            }
            DomainEvent::MemoryCleared { workspace_id, kinds } => {
                let gone: Vec<String> =
                    self.memory_nodes.values().filter(|n| &n.workspace_id == workspace_id && kinds.contains(&n.kind)).map(|n| n.id.clone()).collect();
                self.memory_nodes.retain(|id, _| !gone.contains(id));
                self.memory_edges.retain(|_, e| !gone.contains(&e.from) && !gone.contains(&e.to));
                self.memory_history.retain(|c| !gone.contains(&c.node_id));
            }
            DomainEvent::ViewVersionAdded { .. } | DomainEvent::ViewStoreChanged { .. } | DomainEvent::LoginUpserted { .. }
            | DomainEvent::MemoryConsolidationUpserted { .. }
            | DomainEvent::LoginRemoved { .. }
            | DomainEvent::ConnectorRunRecorded { .. }
            | DomainEvent::ConnectorConfirmationUpserted { .. }
            | DomainEvent::ConnectorEventsDetected { .. }
            | DomainEvent::SourceUpserted { .. }
            | DomainEvent::SourceRemoved { .. } => {}
        }
    }

    pub fn write(&mut self, write: &Write) {
        match write {
            Write::InsertVersion(v) => {
                self.versions.insert((v.view_id.clone(), v.version), v.clone());
            }
            Write::RecordMemoryChange(change) => self.memory_history.push(change.clone()),
            _ => {}
        }
    }
}

impl ReadModel for MemoryModel {
    fn workspace(&self, id: &str) -> Option<Workspace> {
        self.workspaces.get(id).cloned()
    }
    fn view(&self, id: &str) -> Option<View> {
        self.views.get(id).cloned()
    }
    fn run(&self, id: &str) -> Option<Run> {
        self.runs.get(id).cloned()
    }
    fn account(&self, id: &str) -> Option<Account> {
        self.accounts.get(id).cloned()
    }
    fn accounts(&self) -> Vec<Account> {
        let mut list: Vec<_> = self.accounts.values().cloned().collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        list
    }
    fn active_runs(&self) -> Vec<Run> {
        let mut list: Vec<_> = self.runs.values().filter(|r| r.status.is_active()).cloned().collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }
    fn version(&self, view_id: &str, version: u32) -> Option<ViewVersion> {
        self.versions.get(&(view_id.to_string(), version)).cloned()
    }
    fn views_in_workspace(&self, workspace_id: &str) -> Vec<View> {
        self.views.values().filter(|v| v.workspace_id == workspace_id).cloned().collect()
    }
    fn connector(&self, id: &str) -> Option<crate::connectors::Connector> {
        self.connectors.get(id).cloned()
    }
    fn connectors_in_workspace(&self, workspace_id: &str) -> Vec<crate::connectors::Connector> {
        self.connectors.values().filter(|c| c.workspace_id == workspace_id).cloned().collect()
    }
    fn memory_node(&self, id: &str) -> Option<crate::memory_graph::MemoryNode> {
        self.memory_nodes.get(id).cloned()
    }
    fn memory_edge(&self, id: &str) -> Option<crate::memory_graph::MemoryEdge> {
        self.memory_edges.get(id).cloned()
    }
    fn memory_edges(&self, node_id: &str) -> Vec<crate::memory_graph::MemoryEdge> {
        self.memory_edges.values().filter(|e| e.from == node_id || e.to == node_id).cloned().collect()
    }
    fn memory_children(&self, workspace_id: &str, parent_id: Option<&str>) -> Vec<crate::memory_graph::MemoryNode> {
        let mut list: Vec<_> = self
            .memory_nodes
            .values()
            .filter(|n| n.workspace_id == workspace_id && n.kind == crate::memory_graph::NodeKind::Topic && n.parent_id.as_deref() == parent_id)
            .cloned()
            .collect();
        list.sort_by(|a, b| a.title.cmp(&b.title));
        list
    }
    fn task_runs_since(&self, view_id: &str, since: &str) -> u32 {
        self.runs.values().filter(|r| r.view_id == view_id && r.is_task() && r.created_at.as_str() >= since).count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::*;
    use crate::decide::{decide, Signal};
    use crate::tasks::*;
    use crate::decide::new_node;

    const NOW: &str = "2026-11-25T10:00:00Z";

    fn account(id: &str) -> Account {
        Account {
            id: id.into(),
            provider: ProviderKind::Claude,
            kind: AccountKind::Managed,
            label: id.into(),
            home_path: None,
            status: AccountStatus::Ready,
            status_detail: None,
            email: None,
            plan: None,
            cli_version: None,
            created_at: NOW.into(),
            updated_at: NOW.into(),
        }
    }

    fn run(m: &mut MemoryModel, command: Command) -> Result<crate::Decision, crate::Rejection> {
        let command = command.normalize()?;
        let d = decide(m, &command, NOW)?;
        for w in &d.writes {
            m.write(w);
        }
        for e in &d.events {
            m.apply(e);
        }
        Ok(d)
    }

    fn setup() -> MemoryModel {
        let mut m = MemoryModel::default();
        m.apply(&DomainEvent::AccountUpserted { account: account("a1") });
        run(&mut m, Command::WorkspaceCreate(WorkspaceCreate { command_id: "c".into(), workspace_id: "w".into(), name: " Travail ".into() })).unwrap();
        m
    }

    fn create_view(m: &mut MemoryModel, need: &str) -> crate::Decision {
        run(
            m,
            Command::ViewCreate(ViewCreate {
                command_id: "cv".into(),
                view_id: "v".into(),
                run_id: "r1".into(),
                workspace_id: "w".into(),
                need: need.into(),
                model_selection: None,
            }),
        )
        .unwrap()
    }

    #[test]
    fn new_workspace_gets_existing_accounts_and_trimmed_name() {
        let m = setup();
        let ws = m.workspace("w").unwrap();
        assert_eq!(ws.name, "Travail");
        assert_eq!(ws.account_ids, vec!["a1".to_string()]);
        assert_eq!(ws.default_model.unwrap().account_id, "a1");
    }

    #[test]
    fn creating_a_view_queues_its_first_run() {
        let mut m = setup();
        let d = create_view(&mut m, "Suivre les congés\navec détails");
        let view = m.view("v").unwrap();
        assert_eq!(view.title, "Suivre les congés");
        assert_eq!(view.status, ViewStatus::Queued);
        assert_eq!(m.run("r1").unwrap().status, RunStatus::Queued);
        assert_eq!(d.effects.len(), 1);
        assert_eq!(d.effects[0].lane, "view:v");
        assert_eq!(d.effects[0].dedupe_key.as_deref(), Some("run.start:r1"));
    }

    #[test]
    fn a_view_needs_an_account() {
        let mut m = MemoryModel::default();
        run(&mut m, Command::WorkspaceCreate(WorkspaceCreate { command_id: "c".into(), workspace_id: "w".into(), name: "Vide".into() })).unwrap();
        let err = run(
            &mut m,
            Command::ViewCreate(ViewCreate {
                command_id: "cv".into(),
                view_id: "v".into(),
                run_id: "r1".into(),
                workspace_id: "w".into(),
                need: "Notes".into(),
                model_selection: None,
            }),
        )
        .unwrap_err();
        assert_eq!(err.code, "no_account");
    }

    #[test]
    fn explicit_account_must_belong_to_the_workspace() {
        let mut m = setup();
        m.apply(&DomainEvent::AccountUpserted { account: account("other") });
        let err = run(
            &mut m,
            Command::ViewCreate(ViewCreate {
                command_id: "cv".into(),
                view_id: "v".into(),
                run_id: "r1".into(),
                workspace_id: "w".into(),
                need: "Notes".into(),
                model_selection: Some(ModelSelection { account_id: "other".into(), model: String::new() }),
            }),
        )
        .unwrap_err();
        assert_eq!(err.code, "account_not_in_workspace");
    }

    #[test]
    fn a_removed_view_account_falls_back_to_the_workspace_default() {
        let mut m = setup();
        create_view(&mut m, "Notes");
        let mut view = m.view("v").unwrap();
        view.model_selection = Some(ModelSelection { account_id: "gone".into(), model: "x".into() });
        m.apply(&DomainEvent::ViewUpserted { view });
        run(&mut m, Command::ViewSendMessage(ViewSendMessage { command_id: "m".into(), view_id: "v".into(), run_id: "r2".into(), text: "Encore".into(), model_selection: None })).unwrap();
        assert_eq!(m.run("r2").unwrap().model_selection.account_id, "a1");
    }

    #[test]
    fn interrupting_a_queued_run_cancels_it_and_a_running_one_signals() {
        let mut m = setup();
        create_view(&mut m, "Notes");
        let d = run(&mut m, Command::RunInterrupt(RunInterrupt { command_id: "i".into(), run_id: "r1".into() })).unwrap();
        assert!(d.signals.is_empty());
        assert_eq!(m.run("r1").unwrap().status, RunStatus::Cancelled);
        assert_eq!(m.view("v").unwrap().status, ViewStatus::Idle);

        run(&mut m, Command::ViewSendMessage(ViewSendMessage { command_id: "m".into(), view_id: "v".into(), run_id: "r2".into(), text: "Go".into(), model_selection: None })).unwrap();
        let mut r2 = m.run("r2").unwrap();
        r2.status = RunStatus::Running;
        m.apply(&DomainEvent::RunUpserted { run: r2 });
        let d = run(&mut m, Command::RunInterrupt(RunInterrupt { command_id: "i2".into(), run_id: "r2".into() })).unwrap();
        assert_eq!(d.signals, vec![Signal::InterruptRun("r2".into())]);
        assert!(d.events.is_empty());
    }

    #[test]
    fn version_labels_follow_the_size_of_each_change() {
        use VersionChange::*;
        let mut label = None;
        let mut seen = Vec::new();
        for change in [Minor, Minor, Major, Minor, Major, Major] {
            let next = next_version_label(label, change);
            seen.push(format!("{}.{}", next.0, next.1));
            label = Some(next);
        }
        assert_eq!(seen, ["1.0", "1.1", "2.0", "2.1", "3.0", "4.0"], "the first version is 1.0 whatever the change");
        assert_eq!(VersionChange::default(), Minor);
        assert_eq!(version_label_parts(3, 0, 0), (3, 0), "a version saved before labels reads as N.0");
        assert_eq!(version_label_parts(5, 2, 1), (2, 1));
    }

    #[test]
    fn restoring_a_version_creates_a_new_one() {
        let mut m = setup();
        create_view(&mut m, "Notes");
        for (n, html) in [(1u32, "<p>1</p>"), (2, "<p>2</p>")] {
            m.write(&Write::InsertVersion(ViewVersion {
                view_id: "v".into(),
                version: n,
                html: html.into(),
                summary: format!("v{n}"),
                restored_from: None,
                major: 1,
                minor: n - 1,
                author: VersionAuthor::Ai,
                run_id: None,
                created_at: NOW.into(),
            }));
        }
        let mut view = m.view("v").unwrap();
        view.current_version = 2;
        view.latest_version = 2;
        m.apply(&DomainEvent::ViewUpserted { view });
        run(&mut m, Command::ViewRestoreVersion(ViewRestoreVersion { command_id: "rv".into(), view_id: "v".into(), version: 1 })).unwrap();
        let view = m.view("v").unwrap();
        assert_eq!((view.current_version, view.latest_version), (3, 3));
        assert_eq!(m.version("v", 3).unwrap().html, "<p>1</p>");
        assert_eq!(m.version("v", 3).unwrap().author, VersionAuthor::User);
        assert_eq!(m.version("v", 3).unwrap().restored_from, Some(1));
        assert_eq!(m.version("v", 3).unwrap().label(), "1.2", "a restore is a minor step from the latest version");
        let item = m.items.values().find(|i| i.version == Some(3)).expect("a timeline item for the restore");
        assert_eq!(item.message.as_ref().unwrap().params["version"], "1.0", "the item names the restored version by its label");
    }

    #[test]
    fn commands_are_validated_and_trimmed() {
        let too_long = Command::ViewCreate(ViewCreate {
            command_id: "c".into(),
            view_id: "v".into(),
            run_id: "r".into(),
            workspace_id: "w".into(),
            need: "x".repeat(4001),
            model_selection: None,
        });
        assert_eq!(too_long.normalize().unwrap_err().code, "invalid_command");
        let empty = Command::WorkspaceCreate(WorkspaceCreate { command_id: "c".into(), workspace_id: "w".into(), name: "   ".into() });
        assert!(empty.normalize().is_err());
        for bad in [r"..\..\Documents", r"C:\x", "a/b", "", "é"] {
            let cmd = Command::WorkspaceCreate(WorkspaceCreate { command_id: "c".into(), workspace_id: bad.into(), name: "x".into() });
            assert!(cmd.normalize().is_err(), "{bad}");
        }
    }

    #[test]
    fn command_json_matches_the_web_contract() {
        let json = serde_json::json!({
            "type": "view.sendMessage", "commandId": "c", "viewId": "v", "runId": "r", "text": "Salut"
        });
        let cmd: Command = serde_json::from_value(json).unwrap();
        assert!(matches!(cmd, Command::ViewSendMessage(ref c) if c.model_selection.is_none()));
        let event = DomainEvent::AccountRemoved { account_id: "a".into() };
        assert_eq!(serde_json::to_value(&event).unwrap(), serde_json::json!({"type": "account.removed", "accountId": "a"}));
    }

    #[test]
    fn titles_are_shortened() {
        assert_eq!(crate::decide::title_from_need("Court"), "Court");
        let long = "a".repeat(80);
        assert_eq!(crate::decide::title_from_need(&long).chars().count(), 58);
    }

    fn command(value: serde_json::Value) -> Command {
        serde_json::from_value(value).unwrap()
    }

    fn save_task(m: &mut MemoryModel, view: &str, id: &str, model: serde_json::Value) -> Result<crate::Decision, crate::Rejection> {
        run(
            m,
            command(serde_json::json!({
                "type": "view.task.save", "commandId": format!("save-{view}-{id}"), "viewId": view, "author": "ai",
                "task": { "id": id, "label": "Résumer", "instructions": "Summarize.", "input": { "documentId": "string" },
                          "outputKey": "summaries/{documentId}", "trigger": { "kind": "manual" }, "model": model }
            })),
        )
    }

    #[test]
    fn a_task_runs_outside_the_conversation_with_the_fast_model() {
        let mut m = setup();
        create_view(&mut m, "Mails");
        save_task(&mut m, "v", "summarize", serde_json::json!({ "mode": "fast" })).unwrap();
        let d = run(&mut m, command(serde_json::json!({ "type": "view.task.run", "commandId": "t1", "viewId": "v", "taskId": "summarize", "runId": "tr1", "input": { "documentId": "m1" } }))).unwrap();
        let r = m.run("tr1").unwrap();
        assert_eq!((r.kind, r.model_selection.model.as_str(), r.task_id.as_deref()), (RunKind::Task, FAST_MODEL, Some("summarize")));
        assert_eq!(d.effects[0].lane, "view-tasks:v");
        assert!(d.events.iter().all(|e| !matches!(e, DomainEvent::ViewUpserted { .. } | DomainEvent::ItemUpserted { .. })));
        let missing = run(&mut m, command(serde_json::json!({ "type": "view.task.run", "commandId": "t2", "viewId": "v", "taskId": "summarize", "runId": "tr2" })));
        assert_eq!(missing.unwrap_err().message.key, "rejection.missing_input_field");
        // Cancelling a queued task run leaves the view's status alone.
        let status = m.view("v").unwrap().status;
        run(&mut m, command(serde_json::json!({ "type": "run.interrupt", "commandId": "i", "runId": "tr1" }))).unwrap();
        assert_eq!((m.run("tr1").unwrap().status, m.view("v").unwrap().status), (RunStatus::Cancelled, status));
    }

    #[test]
    fn a_task_model_must_use_an_attributed_account() {
        let mut m = setup();
        create_view(&mut m, "Mails");
        let custom = save_task(&mut m, "v", "summarize", serde_json::json!({ "mode": "custom", "selection": { "accountId": "other", "model": "" } }));
        assert_eq!(custom.unwrap_err().code, "account_not_in_workspace");
        save_task(&mut m, "v", "summarize", serde_json::json!({ "mode": "custom", "selection": { "accountId": "a1", "model": "sonnet" } })).unwrap();
        assert_eq!(m.view("v").unwrap().tasks[0].updated_by, Author::Ai);
    }

    #[test]
    fn task_runs_have_a_daily_budget() {
        let mut m = setup();
        create_view(&mut m, "Mails");
        save_task(&mut m, "v", "summarize", serde_json::json!({ "mode": "fast" })).unwrap();
        for i in 0..MAX_TASK_RUNS_PER_DAY {
            let mut r = m.run("r1").unwrap();
            r.id = format!("old{i}");
            r.kind = RunKind::Task;
            m.apply(&DomainEvent::RunUpserted { run: r });
        }
        let over = run(&mut m, command(serde_json::json!({ "type": "view.task.run", "commandId": "t", "viewId": "v", "taskId": "summarize", "runId": "x", "input": { "documentId": "m" } })));
        assert_eq!(over.unwrap_err().code, "task_budget_exceeded");
    }

    #[test]
    fn links_need_an_existing_action_and_approval_is_explicit() {
        let mut m = setup();
        create_view(&mut m, "Mails");
        let mut other = m.view("v").unwrap();
        other.id = "v2".into();
        m.apply(&DomainEvent::ViewUpserted { view: other });
        let add = |m: &mut MemoryModel, id: &str| run(m, command(serde_json::json!({ "type": "view.link.add", "commandId": id, "viewId": "v2", "targetViewId": "v", "actionId": "client_emails" })));
        assert_eq!(add(&mut m, "l0").unwrap_err().code, "action_not_found");
        run(&mut m, command(serde_json::json!({ "type": "view.action.save", "commandId": "a", "viewId": "v",
            "action": { "id": "client_emails", "label": "Mails", "implementation": { "kind": "store_prefix", "prefix": "summaries/" } } }))).unwrap();
        add(&mut m, "l1").unwrap();
        assert!(!m.view("v2").unwrap().uses[0].approved);
        run(&mut m, command(serde_json::json!({ "type": "view.link.approve", "commandId": "ap", "viewId": "v2", "targetViewId": "v", "actionId": "client_emails", "approved": true }))).unwrap();
        assert!(m.view("v2").unwrap().uses[0].approved);
        let removal = run(&mut m, command(serde_json::json!({ "type": "view.action.remove", "commandId": "rm", "viewId": "v", "actionId": "client_emails" })));
        assert_eq!(removal.unwrap_err().code, "action_in_use");
        run(&mut m, command(serde_json::json!({ "type": "view.action.remove", "commandId": "rm2", "viewId": "v", "actionId": "client_emails", "force": true }))).unwrap();
        assert!(m.view("v2").unwrap().uses.is_empty() && m.view("v").unwrap().actions.is_empty());
    }

    #[test]
    fn the_user_edits_the_memory_of_a_workspace() {
        use crate::memory_graph::*;
        let mut m = setup();
        let c = |m: &mut MemoryModel, v: serde_json::Value| run(m, command(v));
        c(&mut m, serde_json::json!({ "type": "memory.fact.save", "commandId": "f", "workspaceId": "w", "nodeId": "fact1", "text": " Clôture le 5 " })).unwrap();
        assert_eq!(m.memory_node("fact1").unwrap().title, "Clôture le 5");
        c(&mut m, serde_json::json!({ "type": "memory.entity.save", "commandId": "e", "workspaceId": "w", "nodeId": "jpm", "name": "Jean-Pierre Martin",
            "entityKind": "person", "aliases": ["JPM", " "], "note": "DAF d'Arcadia" })).unwrap();
        assert_eq!(m.memory_node("jpm").unwrap().aliases, vec!["JPM".to_string()]);
        m.apply(&DomainEvent::MemoryNodeUpserted { node: MemoryNode { short: "Facture contestée".into(), ..new_node("w", "t1", NodeKind::Topic, "Litige", NOW) } });
        c(&mut m, serde_json::json!({ "type": "memory.edge.add", "commandId": "a1", "workspaceId": "w", "from": "t1", "to": "jpm", "kind": "related" })).unwrap();
        // Editing a node of the tree records what it was.
        c(&mut m, serde_json::json!({ "type": "memory.node.edit", "commandId": "ed", "workspaceId": "w", "nodeId": "t1", "title": "Litige Arcadia", "short": "Avoir attendu", "body": "" })).unwrap();
        assert_eq!(m.memory_node("t1").unwrap().changes, 1);
        assert_eq!(m.memory_history[0].before.as_ref().unwrap().short, "Facture contestée");
        assert_eq!(m.memory_history[0].by, MemoryAuthor::User);
        let too_long = c(&mut m, serde_json::json!({ "type": "memory.node.edit", "commandId": "ed2", "workspaceId": "w", "nodeId": "t1", "title": "x", "short": "x".repeat(1025) }));
        assert!(too_long.is_err());
        // Removing a node of the tree only hides it; its links stay for the consolidation.
        c(&mut m, serde_json::json!({ "type": "memory.node.remove", "commandId": "rm", "workspaceId": "w", "nodeId": "t1" })).unwrap();
        assert!(m.memory_node("t1").unwrap().deleted_at.is_some() && !m.memory_edges("jpm").is_empty());
        // Forgetting a lexicon entry removes it with its links.
        c(&mut m, serde_json::json!({ "type": "memory.node.remove", "commandId": "rm1", "workspaceId": "w", "nodeId": "jpm" })).unwrap();
        assert!(m.memory_node("jpm").is_none() && m.memory_edges("t1").is_empty());
        // Clearing keeps the profile unless asked.
        c(&mut m, serde_json::json!({ "type": "memory.clear", "commandId": "cl", "workspaceId": "w" })).unwrap();
        assert!(m.memory_node("t1").is_none() && m.memory_node("fact1").is_some());
        c(&mut m, serde_json::json!({ "type": "memory.clear", "commandId": "cl2", "workspaceId": "w", "profile": true })).unwrap();
        assert!(m.memory_node("fact1").is_none());
        // Another workspace cannot touch it.
        c(&mut m, serde_json::json!({ "type": "memory.fact.save", "commandId": "f2", "workspaceId": "w", "nodeId": "fact2", "text": "Tableaux" })).unwrap();
        let other = c(&mut m, serde_json::json!({ "type": "memory.node.remove", "commandId": "rm2", "workspaceId": "nope", "nodeId": "fact2" }));
        assert!(other.is_err());
    }
}
