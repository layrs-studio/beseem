//! Workspace sources: data a connector refreshes on a schedule, that views and tasks read
//! instead of each calling the site. Every refresh goes through the same steps: verify
//! the shape, extract the fields wanted, validate the result; unchanged data (same
//! fingerprint) is not written again.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

pub const MIN_SOURCE_MINUTES: u32 = 15;
pub const MAX_SOURCES_PER_WORKSPACE: usize = 50;
/// What a source may hold once extracted.
pub const MAX_SOURCE_BYTES: usize = 2_000_000;
pub const MAX_SOURCE_ITEMS: usize = 5_000;

/// What the connector's action must return.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SourceShape {
    /// A list of objects (invoices, e-mails, rows…).
    List,
    /// One object (a balance, a profile…).
    Object,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SourceStatus {
    /// Not synced yet.
    New,
    Ready,
    /// The last refresh failed; the data of the one before is kept.
    Failed,
}

/// How a source is defined (by the AI or the user).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourceDefinition {
    pub id: String,
    /// Shown to the user, in their language.
    pub label: String,
    pub connector_id: String,
    /// A reading action of the connector.
    pub action_id: String,
    #[serde(default)]
    #[ts(type = "unknown")]
    pub input: Value,
    pub shape: SourceShape,
    /// For a list: the fields kept of each item (empty: all of them).
    #[serde(default)]
    pub fields: Vec<String>,
    /// For a list: the field every item must have (an invoice number…), if any.
    #[serde(default)]
    pub key: Option<String>,
    pub every_minutes: u32,
}

/// A source of a workspace, with where its last refresh stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Source {
    pub workspace_id: String,
    #[serde(flatten)]
    #[ts(flatten)]
    pub definition: SourceDefinition,
    pub status: SourceStatus,
    /// sha256 of the extracted data: same fingerprint, nothing changed.
    pub fingerprint: Option<String>,
    /// Number of items (lists), or 1.
    pub item_count: u32,
    /// When the data last changed.
    pub synced_at: Option<String>,
    /// When it was last checked, changed or not.
    pub checked_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn is_valid_id(id: &str) -> bool {
    crate::commands::is_valid_id(id) && id.len() <= 40
}

impl SourceDefinition {
    /// Checks and trims a definition; the connector and its action are checked by the server.
    pub fn normalized(mut self) -> Result<Self, String> {
        if !is_valid_id(&self.id) {
            return Err("invalid source id: letters, digits, - and _ only".into());
        }
        self.label = self.label.trim().chars().take(80).collect();
        if self.label.is_empty() {
            return Err("a source needs a label".into());
        }
        if self.input.is_null() {
            self.input = Value::Object(Default::default());
        }
        if !self.input.is_object() {
            return Err("the input must be an object".into());
        }
        self.every_minutes = self.every_minutes.clamp(MIN_SOURCE_MINUTES, 7 * 24 * 60);
        self.fields = self.fields.into_iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).take(50).collect();
        self.key = self.key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        if self.shape == SourceShape::Object && (!self.fields.is_empty() || self.key.is_some()) {
            return Err("fields and key are for list sources".into());
        }
        if let (Some(key), false) = (&self.key, self.fields.is_empty()) {
            if !self.fields.contains(key) {
                self.fields.push(key.clone());
            }
        }
        Ok(self)
    }

    /// Verify, extract, validate: what the action returned, made into the source's data.
    pub fn extract(&self, output: &Value) -> Result<Value, String> {
        let data = match (self.shape, output) {
            (SourceShape::Object, Value::Object(_)) => output.clone(),
            (SourceShape::Object, _) => return Err("the action must return an object for this source".into()),
            (SourceShape::List, Value::Array(items)) => {
                if items.len() > MAX_SOURCE_ITEMS {
                    return Err(format!("{} items: more than {MAX_SOURCE_ITEMS}", items.len()));
                }
                let mut kept = Vec::with_capacity(items.len());
                for (n, item) in items.iter().enumerate() {
                    let Value::Object(map) = item else { return Err(format!("item {n} is not an object")) };
                    if let Some(key) = &self.key {
                        if map.get(key).is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())) {
                            return Err(format!("item {n} has no `{key}`"));
                        }
                    }
                    kept.push(if self.fields.is_empty() {
                        item.clone()
                    } else {
                        Value::Object(map.iter().filter(|(k, _)| self.fields.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect())
                    });
                }
                Value::Array(kept)
            }
            (SourceShape::List, _) => return Err("the action must return a list for this source".into()),
        };
        let size = data.to_string().len();
        if size > MAX_SOURCE_BYTES {
            return Err(format!("{size} bytes: more than {MAX_SOURCE_BYTES}; keep fewer fields"));
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(fields: &[&str], key: Option<&str>) -> SourceDefinition {
        SourceDefinition {
            id: "factures".into(),
            label: " Factures ".into(),
            connector_id: "c".into(),
            action_id: "invoices".into(),
            input: Value::Null,
            shape: SourceShape::List,
            fields: fields.iter().map(|f| f.to_string()).collect(),
            key: key.map(str::to_string),
            every_minutes: 5,
        }
        .normalized()
        .unwrap()
    }

    #[test]
    fn a_definition_is_trimmed_and_bounded() {
        let d = list(&["amount"], Some("number"));
        assert_eq!((d.label.as_str(), d.every_minutes, d.input.clone()), ("Factures", MIN_SOURCE_MINUTES, json!({})));
        assert_eq!(d.fields, vec!["amount", "number"], "the key is always kept");
        let object = SourceDefinition { shape: SourceShape::Object, ..list(&["x"], None) };
        assert!(object.normalized().is_err());
    }

    #[test]
    fn verify_extract_validate() {
        let d = list(&["number", "amount"], Some("number"));
        let out = json!([{ "number": "F-1", "amount": 10, "secret": "x" }, { "number": "F-2", "amount": 20 }]);
        assert_eq!(d.extract(&out).unwrap(), json!([{ "number": "F-1", "amount": 10 }, { "number": "F-2", "amount": 20 }]));
        assert!(d.extract(&json!({ "number": "F-1" })).is_err(), "not a list");
        assert!(d.extract(&json!([{ "amount": 1 }])).is_err(), "no key");
        assert!(d.extract(&json!(["F-1"])).is_err(), "not an object");
        let all = list(&[], None);
        assert_eq!(all.extract(&out).unwrap(), out);
    }
}
