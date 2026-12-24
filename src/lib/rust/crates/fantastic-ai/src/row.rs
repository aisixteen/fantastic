//! A ROW OF THE CHAT, SHARED (#1357). The head cache ([`crate::memory`]) holds each stored row
//! once. Whoever reads the chat (a page, a pass, a fold) takes the rows by pointer, so a read
//! costs by what it answers and not by how long the chat is; a row is copied only where it is
//! changed.

use std::borrow::Cow;
use std::sync::Arc;

use serde_json::{Map, Value};

/// One stored row and, beside it, what the model kept of its reply blocks (block pid to
/// summary, #641). A reply with a summary is a large one: the summary never copies it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    value: Arc<Value>,
    kept: Option<Arc<Map<String, Value>>>,
}

impl Row {
    /// `kept` (block pid to summary) put on this row, over what was kept of it before.
    pub(crate) fn keep(&mut self, kept: Map<String, Value>) {
        Arc::make_mut(self.kept.get_or_insert_with(Arc::default)).extend(kept);
    }

    /// Set the row's `key`, in this reader's own copy of it.
    pub(crate) fn set(&mut self, key: &str, value: Value) {
        Arc::make_mut(&mut self.value)[key] = value;
    }
}

impl From<Value> for Row {
    fn from(value: Value) -> Self {
        Self {
            value: Arc::new(value),
            kept: None,
        }
    }
}

/// The row as it is stored; as its readers see it, [`AsRow::shown`].
impl std::ops::Deref for Row {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.value
    }
}

/// A row to read: one the chat holds ([`Row`]), or a plain value (a message of a request).
pub trait AsRow: Clone + From<Value> {
    /// The row as it is stored.
    fn stored(&self) -> &Value;
    /// The row as its readers see it: what the model kept of it in its `attributes.keep`.
    fn shown(&self) -> Cow<'_, Value>;
}

impl AsRow for Value {
    fn stored(&self) -> &Value {
        self
    }
    fn shown(&self) -> Cow<'_, Value> {
        Cow::Borrowed(self)
    }
}

impl AsRow for Row {
    fn stored(&self) -> &Value {
        &self.value
    }
    fn shown(&self) -> Cow<'_, Value> {
        let Some(kept) = &self.kept else {
            return Cow::Borrowed(&self.value);
        };
        let mut row = Value::clone(&self.value);
        let kept = Map::clone(kept);
        match row["attributes"]["keep"].as_object_mut() {
            Some(had) => had.extend(kept),
            None => row["attributes"]["keep"] = Value::Object(kept),
        }
        Cow::Owned(row)
    }
}

/// `rows` as they are stored, in order.
pub(crate) fn values<R: AsRow>(
    rows: &[R],
) -> std::iter::Map<std::slice::Iter<'_, R>, fn(&R) -> &Value> {
    rows.iter().map(R::stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A copy of a row is the same row; what is kept of it, or set in it, is the copy's alone.
    #[test]
    fn a_row_is_shared_until_it_is_changed() {
        let held = Row::from(json!({"id": 1, "content": "c", "attributes": {"ts": 1.0}}));
        let mut read = held.clone();
        read.keep(Map::from_iter([("3".to_string(), json!("three"))]));
        assert!(Arc::ptr_eq(&held.value, &read.value), "one row in memory");
        assert_eq!(read["attributes"], json!({"ts": 1.0}), "as stored");
        assert_eq!(
            read.shown()["attributes"],
            json!({"ts": 1.0, "keep": {"3": "three"}})
        );
        assert!(matches!(held.shown(), Cow::Borrowed(_)), "nothing kept");
        read.set("content", json!("changed"));
        assert_eq!(held["content"], "c");
        assert_eq!(read["content"], "changed");
    }
}
