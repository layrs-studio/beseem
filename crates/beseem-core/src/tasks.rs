//! View tasks (background AI jobs a view declares), the actions a view exposes to the
//! other views of its workspace, and the links a view declares to use them.

use crate::commands::is_valid_id;
use crate::entities::ModelSelection;
use crate::{Message, Rejection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use ts_rs::TS;

/// Model id meaning "the fast model of this account's provider" (Haiku for Claude, a
/// mini model for ChatGPT). Resolved when the run starts.
pub const FAST_MODEL: &str = "@fast";

/// Model id meaning "the balanced model of this account's provider" (Sonnet for Claude,
/// the current Sol model for ChatGPT): used for connector work. Resolved when the run starts.
pub const BALANCED_MODEL: &str = "@balanced";

pub const MAX_TASKS_PER_VIEW: usize = 20;
pub const MAX_ACTIONS_PER_VIEW: usize = 20;
pub const MAX_LINKS_PER_VIEW: usize = 50;
/// Task runs a view may start per day, whatever triggers them.
pub const MAX_TASK_RUNS_PER_DAY: u32 = 200;
pub const MIN_INTERVAL_MINUTES: u32 = 15;
/// A connector_event trigger's connector meaning "every connector of the workspace the
/// view may use".
pub const ANY_CONNECTOR: &str = "*";
/// Input field of a run started by connector events: the new items.
pub const EVENTS_INPUT: &str = "events";

/// Who last changed a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Author {
    Ai,
    User,
}

/// When a task runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TaskTrigger {
    /// From the canvas (`beseem.tasks.run`) or the view settings.
    Manual,
    /// Every `minutes` minutes while Beseem is open.
    Interval { minutes: u32 },
    /// Once a day at `time` ("08:30", the PC's local time), or as soon as Beseem opens after it.
    Daily { time: String },
    /// When something happens in a connector of the workspace (`event`: "mail.new"…),
    /// checked every minute while Beseem is open. The run gets the new items in its
    /// `events` input; `filter` keeps only matching ones, without any AI. `connector_id`
    /// "*" ([`ANY_CONNECTOR`]) listens to every connector of the workspace reporting `event`.
    #[serde(rename_all = "camelCase")]
    ConnectorEvent {
        connector_id: String,
        event: String,
        #[serde(default)]
        filter: String,
    },
}

impl TaskTrigger {
    pub fn is_scheduled(&self) -> bool {
        !matches!(self, TaskTrigger::Manual)
    }
}

/// Which model runs a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "mode", rename_all = "snake_case")]
#[ts(export)]
pub enum TaskModel {
    /// The fast model of the view's account.
    Fast,
    /// The view's own model.
    View,
    /// A chosen account and model.
    Custom { selection: ModelSelection },
}

/// A task as defined by the AI or the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TaskDefinition {
    pub id: String,
    /// Shown to the user, in their language.
    pub label: String,
    pub instructions: String,
    /// Input fields: name → "string" | "number" | "boolean" | "json", "?" suffix = optional.
    #[serde(default)]
    #[ts(type = "Record<string, string>")]
    pub input: BTreeMap<String, String>,
    /// Store key the result is written to; `{field}` placeholders are filled from the input.
    pub output_key: String,
    pub trigger: TaskTrigger,
    pub model: TaskModel,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

/// A task of a view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewTask {
    #[serde(flatten)]
    #[ts(flatten)]
    pub definition: TaskDefinition,
    pub updated_by: Author,
    pub updated_at: String,
}

/// How an exposed action answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ActionImpl {
    /// Returns one value of the exposing view's store (`{field}` placeholders allowed).
    StoreKey { key: String },
    /// Returns every value whose key starts with `prefix`.
    StorePrefix { prefix: String },
    /// Runs one of the exposing view's tasks with the call's input and returns its result.
    Task {
        #[serde(rename = "taskId")]
        #[ts(rename = "taskId")]
        task_id: String,
    },
}

impl ActionImpl {
    /// Store reads cost nothing; running a task uses the AI and needs the user's approval.
    pub fn needs_approval(&self) -> bool {
        matches!(self, ActionImpl::Task { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ActionDefinition {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    #[ts(type = "Record<string, string>")]
    pub input: BTreeMap<String, String>,
    pub implementation: ActionImpl,
}

/// An action a view exposes to the other views of its workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ViewAction {
    #[serde(flatten)]
    #[ts(flatten)]
    pub definition: ActionDefinition,
    pub updated_at: String,
}

/// An action of another view that this view declared it uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ActionLink {
    pub view_id: String,
    pub action_id: String,
    /// Required for actions that run a task; store reads need no approval.
    pub approved: bool,
}

fn invalid(key: &str) -> Rejection {
    Rejection::invalid(Message::new(key))
}

fn text(value: &str, max: usize, key: &str) -> Result<String, Rejection> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max {
        return Err(invalid(key));
    }
    Ok(trimmed.to_string())
}

fn schema(input: &BTreeMap<String, String>) -> Result<(), Rejection> {
    if input.len() > 20 {
        return Err(invalid("rejection.invalid_input_schema"));
    }
    for (name, kind) in input {
        let base = kind.strip_suffix('?').unwrap_or(kind);
        if !is_valid_id(name) || name.len() > 40 || !matches!(base, "string" | "number" | "boolean" | "json") {
            return Err(invalid("rejection.invalid_input_schema"));
        }
    }
    Ok(())
}

fn key_template(key: &str) -> Result<String, Rejection> {
    let key = key.trim();
    if key.is_empty() || key.len() > 200 {
        return Err(invalid("rejection.invalid_key"));
    }
    Ok(key.to_string())
}

/// "08:30" → minutes since midnight.
pub fn parse_time(value: &str) -> Option<u32> {
    let (h, m) = value.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

impl TaskDefinition {
    /// Checks and trims a task definition.
    pub fn normalized(mut self) -> Result<Self, Rejection> {
        if !is_valid_id(&self.id) || self.id.len() > 40 {
            return Err(invalid("rejection.invalid_task_id"));
        }
        self.label = text(&self.label, 80, "rejection.invalid_label")?;
        self.instructions = text(&self.instructions, 4000, "rejection.invalid_instructions")?;
        schema(&self.input)?;
        self.output_key = key_template(&self.output_key)?;
        match &mut self.trigger {
            TaskTrigger::Manual => {}
            TaskTrigger::Interval { minutes } => {
                if !(MIN_INTERVAL_MINUTES..=7 * 24 * 60).contains(minutes) {
                    return Err(Rejection::invalid(Message::new("rejection.invalid_interval").with("min", MIN_INTERVAL_MINUTES)));
                }
            }
            TaskTrigger::Daily { time } => {
                if parse_time(time).is_none() {
                    return Err(invalid("rejection.invalid_time"));
                }
            }
            TaskTrigger::ConnectorEvent { connector_id, event, filter } => {
                // A built-in connector's event, or one a website connector's script declares.
                let known = crate::connectors::CONNECTOR_EVENTS.iter().any(|(kind, _)| kind == event) || (is_valid_id(event) && event.len() <= 40);
                if !(is_valid_id(connector_id) || connector_id == ANY_CONNECTOR) || !known {
                    return Err(invalid("rejection.invalid_event"));
                }
                if filter.chars().count() > 300 {
                    return Err(invalid("rejection.invalid_event"));
                }
                *filter = filter.trim().to_string();
                // The run gets the new items here.
                self.input.entry(EVENTS_INPUT.into()).or_insert_with(|| "json?".into());
            }
        }
        // Nothing provides an input to a scheduled run.
        if self.trigger.is_scheduled() && self.input.values().any(|kind| !kind.ends_with('?')) {
            return Err(invalid("rejection.scheduled_task_with_input"));
        }
        Ok(self)
    }
}

impl ActionDefinition {
    pub fn normalized(mut self) -> Result<Self, Rejection> {
        if !is_valid_id(&self.id) || self.id.len() > 40 {
            return Err(invalid("rejection.invalid_action_id"));
        }
        self.label = text(&self.label, 80, "rejection.invalid_label")?;
        self.description = self.description.trim().chars().take(500).collect();
        schema(&self.input)?;
        self.implementation = match self.implementation {
            ActionImpl::StoreKey { key } => ActionImpl::StoreKey { key: key_template(&key)? },
            ActionImpl::StorePrefix { prefix } => ActionImpl::StorePrefix { prefix: key_template(&prefix)? },
            ActionImpl::Task { task_id } => ActionImpl::Task { task_id },
        };
        Ok(self)
    }
}

/// Checks a call's input against a schema; unknown fields are refused.
pub fn validate_input(schema: &BTreeMap<String, String>, input: &Value) -> Result<(), Message> {
    let empty = serde_json::Map::new();
    let fields = match input {
        Value::Object(map) => map,
        Value::Null => &empty,
        _ => return Err(Message::new("rejection.invalid_input")),
    };
    for name in fields.keys() {
        if !schema.contains_key(name) {
            return Err(Message::new("rejection.unknown_input_field").with("field", name));
        }
    }
    for (name, kind) in schema {
        let optional = kind.ends_with('?');
        let base = kind.trim_end_matches('?');
        match fields.get(name) {
            None | Some(Value::Null) if optional => {}
            None | Some(Value::Null) => return Err(Message::new("rejection.missing_input_field").with("field", name)),
            Some(value) => {
                let ok = match base {
                    "string" => value.is_string(),
                    "number" => value.is_number(),
                    "boolean" => value.is_boolean(),
                    _ => true,
                };
                if !ok {
                    return Err(Message::new("rejection.invalid_input_field").with("field", name).with("type", base));
                }
            }
        }
    }
    Ok(())
}

/// Fills `{field}` placeholders of a store key from an input. Values are flattened to
/// key-safe text, so an input cannot reach another part of the store.
pub fn fill_key(template: &str, input: &Value) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &rest[start + 1..start + len];
        let value = match input.get(name) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        out.extend(value.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).take(100));
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(trigger: TaskTrigger, input: &[(&str, &str)]) -> TaskDefinition {
        TaskDefinition {
            id: "summarize".into(),
            label: " Résumer ".into(),
            instructions: "Summarize.".into(),
            input: input.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            output_key: "summaries/{documentId}".into(),
            trigger,
            model: TaskModel::Fast,
            enabled: true,
        }
    }

    #[test]
    fn task_definitions_are_checked() {
        assert_eq!(task(TaskTrigger::Manual, &[("documentId", "string")]).normalized().unwrap().label, "Résumer");
        assert!(task(TaskTrigger::Interval { minutes: 5 }, &[]).normalized().is_err());
        assert!(task(TaskTrigger::Daily { time: "25:00".into() }, &[]).normalized().is_err());
        assert!(task(TaskTrigger::Daily { time: "08:30".into() }, &[]).normalized().is_ok());
        let scheduled_with_input = task(TaskTrigger::Interval { minutes: 60 }, &[("documentId", "string")]).normalized();
        assert_eq!(scheduled_with_input.unwrap_err().message.key, "rejection.scheduled_task_with_input");
        assert!(task(TaskTrigger::Manual, &[("x", "date")]).normalized().is_err());
    }

    #[test]
    fn inputs_are_validated() {
        let schema: BTreeMap<String, String> = [("documentId".into(), "string".into()), ("days".into(), "number?".into())].into();
        assert!(validate_input(&schema, &json!({ "documentId": "a" })).is_ok());
        assert_eq!(validate_input(&schema, &json!({})).unwrap_err().key, "rejection.missing_input_field");
        assert_eq!(validate_input(&schema, &json!({ "documentId": 1 })).unwrap_err().key, "rejection.invalid_input_field");
        assert_eq!(validate_input(&schema, &json!({ "documentId": "a", "x": 1 })).unwrap_err().key, "rejection.unknown_input_field");
    }

    #[test]
    fn keys_are_filled_with_safe_text() {
        assert_eq!(fill_key("summaries/{documentId}", &json!({ "documentId": "m-42" })), "summaries/m-42");
        assert_eq!(fill_key("s/{id}", &json!({ "id": "../x y" })), "s/.._x_y");
        assert_eq!(fill_key("n/{count}", &json!({ "count": 3 })), "n/3");
        assert_eq!(fill_key("plain", &json!({})), "plain");
    }
}
