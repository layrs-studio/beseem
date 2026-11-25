//! Running view tasks on request and calls between views: a view uses an action that
//! another view of its workspace exposes.

use crate::orchestrator::Orchestrator;
use crate::store::Store;
use anyhow::{anyhow, bail, Result};
use beseem_core::decide::ReadModel;
use beseem_core::rpc::CallReply;
use beseem_core::*;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

/// What an action call needs once its checks passed.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionOutcome {
    /// The answer, read from the exposing view's store.
    Value(Value),
    /// The action runs a task of the exposing view: queue it and wait for its result.
    RunTask { view_id: String, task_id: String, input: Value },
}

/// Checks that `caller` may call `action_id` of `target` with `input`, and reads the
/// answer when it comes from the store.
pub fn resolve(store: &Store, caller_view_id: &str, target_view_id: &str, action_id: &str, input: &Value) -> Result<ActionOutcome> {
    let Some(caller) = store.view(caller_view_id).filter(|v| v.archived_at.is_none()) else {
        bail!("The calling view no longer exists.")
    };
    let target = store
        .view(target_view_id)
        .filter(|v| v.archived_at.is_none() && v.workspace_id == caller.workspace_id && v.id != caller.id);
    let Some(target) = target else { bail!("View `{target_view_id}` is not another view of this workspace.") };
    let Some(action) = target.actions.iter().find(|a| a.definition.id == action_id) else {
        bail!("Action `{action_id}` is not exposed by that view.")
    };
    let Some(link) = caller.uses.iter().find(|l| l.view_id == target.id && l.action_id == action_id) else {
        bail!("Declare the action with action_use before calling it.")
    };
    if action.definition.implementation.needs_approval() && !link.approved {
        bail!("The user has not allowed this view to run `{action_id}` yet (view settings, Links tab).")
    }
    validate_input(&action.definition.input, input).map_err(|m| anyhow!("Invalid input: {m}"))?;
    Ok(match &action.definition.implementation {
        ActionImpl::StoreKey { key } => {
            let key = fill_key(key, input);
            let value = store.store_entries(&target.id).into_iter().find(|e| e.key == key).map(|e| e.value);
            ActionOutcome::Value(value.unwrap_or(Value::Null))
        }
        ActionImpl::StorePrefix { prefix } => {
            let prefix = fill_key(prefix, input);
            let entries = store
                .store_entries(&target.id)
                .into_iter()
                .filter(|e| e.key.starts_with(&prefix))
                .take(200)
                .map(|e| json!({ "key": e.key, "value": e.value, "updatedAt": e.updated_at }))
                .collect();
            ActionOutcome::Value(Value::Array(entries))
        }
        ActionImpl::Task { task_id } => {
            ActionOutcome::RunTask { view_id: target.id.clone(), task_id: task_id.clone(), input: input.clone() }
        }
    })
}

/// Queues a run of a task, or joins an identical one already queued or running, and
/// waits for it until `timeout` (then returns it still running).
pub async fn run_task(orch: &Orchestrator, view_id: &str, task_id: &str, input: Value, timeout: Duration) -> Result<CallReply> {
    let input = if input.is_null() { json!({}) } else { input };
    // Subscribed before dispatching, so the end of the run cannot be missed.
    let mut events = orch.subscribe();
    let same = |r: &Run| r.is_task() && r.view_id == view_id && r.task_id.as_deref() == Some(task_id) && r.task_input.as_ref() == Some(&input);
    let existing = orch.read(|s| s.active_runs()).into_iter().find(same);
    let run_id = match existing {
        Some(run) => run.id,
        None => {
            let run_id = format!("run_{}", uuid::Uuid::new_v4().simple());
            let result = orch.dispatch(json!({
                "type": "view.task.run", "commandId": format!("cmd_{}", uuid::Uuid::new_v4().simple()),
                "viewId": view_id, "taskId": task_id, "runId": run_id, "input": input,
            }));
            if !result.ok {
                return Ok(CallReply::refused(result.message.unwrap_or_else(|| Message::new("rejection.unknown"))));
            }
            run_id
        }
    };
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let run = orch.run(&run_id).ok_or_else(|| anyhow!("run disappeared"))?;
        if !run.status.is_active() {
            let value = if run.status == RunStatus::Completed { task_output(orch, &run) } else { Value::Null };
            return Ok(CallReply { run_id: Some(run_id), status: Some(run.status), value, error: run.error });
        }
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Err(_) => return Ok(CallReply { run_id: Some(run_id), status: Some(run.status), value: Value::Null, error: None }),
            Ok(Ok(_)) | Ok(Err(RecvError::Lagged(_))) => {}
            Ok(Err(RecvError::Closed)) => bail!("server stopping"),
        }
    }
}

/// The value a completed task run wrote to its output key.
pub fn task_output(orch: &Orchestrator, run: &Run) -> Value {
    orch.read(|s| {
        let view = s.view(&run.view_id)?;
        let task = view.tasks.iter().find(|t| Some(&t.definition.id) == run.task_id.as_ref())?;
        let key = fill_key(&task.definition.output_key, run.task_input.as_ref().unwrap_or(&Value::Null));
        s.store_entries(&view.id).into_iter().find(|e| e.key == key).map(|e| e.value)
    })
    .unwrap_or(Value::Null)
}
