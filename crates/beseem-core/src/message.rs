//! User-facing text sent by the server. The server never writes sentences for users:
//! it sends a catalog key and its parameters, and the web app translates them.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// A translatable message: `key` names an entry of the web app's catalog
/// (`apps/web/src/i18n`), `params` fill its `{placeholders}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct Message {
    pub key: String,
    #[serde(default)]
    #[ts(type = "Record<string, string>")]
    pub params: BTreeMap<String, String>,
}

impl Message {
    /// Key used for text that cannot be translated (raw output of a provider CLI).
    pub const RAW: &'static str = "raw";

    pub fn new(key: impl Into<String>) -> Self {
        Self { key: key.into(), params: BTreeMap::new() }
    }

    pub fn with(mut self, name: &str, value: impl ToString) -> Self {
        self.params.insert(name.into(), value.to_string());
        self
    }

    /// Untranslatable text, shown as is.
    pub fn raw(text: impl Into<String>) -> Self {
        Self::new(Self::RAW).with("text", text.into())
    }
}

impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.key == Self::RAW {
            return f.write_str(self.params.get("text").map(String::as_str).unwrap_or_default());
        }
        f.write_str(&self.key)?;
        for (name, value) in &self.params {
            write!(f, " {name}={value}")?;
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Message {
                key: String,
                #[serde(default)]
                params: BTreeMap<String, String>,
            },
            // Rows written before messages were translatable held plain text.
            Text(String),
        }
        Ok(match Stored::deserialize(deserializer)? {
            Stored::Message { key, params } => Message { key, params },
            Stored::Text(text) => Message::raw(text),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_from_older_rows_is_read_as_raw() {
        let message: Message = serde_json::from_str("\"Ancien texte\"").unwrap();
        assert_eq!(message, Message::raw("Ancien texte"));
        let message: Message = serde_json::from_str(r#"{"key":"run.interrupted"}"#).unwrap();
        assert_eq!(message, Message::new("run.interrupted"));
    }

    #[test]
    fn params_are_strings() {
        assert_eq!(serde_json::to_string(&Message::new("a").with("n", 2)).unwrap(), r#"{"key":"a","params":{"n":"2"}}"#);
    }
}
