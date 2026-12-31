//! THE DRAFT: everything one set-up holds between two questions. It is the `request_id` of the
//! script's last question, so it is stored with the chat and a restart goes on from it.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A required field of the provider's record that has no usual value.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Field {
    pub name: String,
    /// Its type, as the bundle's record declares it.
    #[serde(rename = "type")]
    pub ty: String,
    pub hint: String,
}

/// The provider the chat had when the set-up began.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Old {
    pub provider: String,
    pub name: String,
    pub set: Map<String, Value>,
    /// It sits under the setup backend, or under the chat itself: it goes when another takes
    /// its place.
    pub ours: bool,
    /// The chat ran on it: its values can be put back.
    pub worked: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Draft {
    /// The provider's bundle: its name, and the module a record names.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub module: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ask: Vec<Field>,
    /// Whether its record takes a key, and must have one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyed: Option<bool>,
    /// The person's answer: a key, or none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<bool>,
    /// The key's entry is declared for this address and the person saved the key.
    #[serde(skip_serializing_if = "is_false")]
    pub saved: bool,
    /// The key store the person picked for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    /// The key store that holds the key's entry since it was last asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The settings were asked for.
    #[serde(skip_serializing_if = "is_false")]
    pub settled: bool,
    /// The fields of the provider's record, as they are to be.
    pub set: Map<String, Value>,
    /// The same fields as its record holds them now.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub now: Map<String, Value>,
    /// The chat's `context_window`, when the person set it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<Value>,
    /// The provider agent, once it exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// That agent was there before: the person picked it, and these were its values. The chat is
    /// put on it; it is never removed, and the chat's model is no change to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picked: Option<Map<String, Value>>,
    /// What the chat's record names now (`provider_id`, `model`, `context_window`).
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub chat: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<Old>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(b: &bool) -> bool {
    !*b
}

impl Draft {
    /// A field of the record to be, as text.
    pub(crate) fn text(&self, field: &str) -> &str {
        self.set.get(field).and_then(Value::as_str).unwrap_or("")
    }

    /// The fields whose value is not the one the record holds; one taken away is `null`.
    pub(crate) fn changed(&self) -> Map<String, Value> {
        let same = |k: &str, v: &Value| self.now.get(k).unwrap_or(&Value::Null) == v;
        let mut out: Map<String, Value> = self
            .set
            .iter()
            .filter(|(k, v)| !same(k, v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for k in self.now.keys().filter(|k| !self.set.contains_key(*k)) {
            out.insert(k.clone(), Value::Null);
        }
        out
    }
}
