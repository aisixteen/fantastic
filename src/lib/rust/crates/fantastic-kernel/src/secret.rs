//! SECRET MARKS on a send item.
//!
//! An item may carry `secret: ["<dotted path>", ...]` — paths INTO its payload
//! (`"fields.api_key"`; a step into a list is its position, `"items.0.key"`). The handler gets the payload as sent; everything the
//! kernel keeps or shows of the call — the call row, the state stream's
//! `payload`/`summary`, the inbox mirrors to watchers — carries it AS SHOWN:
//! each marked value replaced by [`SHOWN`]. A path naming nothing is skipped;
//! `type` cannot be marked (the verb is routing, not data). A handler reads the
//! marks as [`current_secret`] and marks its own onward send the same way.
//! A BUNDLE may name such paths too — of a call (`Bundle::payload_secret`, added
//! to the item's marks) and of its reply (`Bundle::reply_secret`, carried as
//! `Outcome::secret`, shown by `crate::ledger::stored_outcome`).

use std::sync::{Arc, Mutex};

use serde_json::Value;

/// What a marked value is shown as.
pub const SHOWN: &str = "[secret]";

tokio::task_local! {
    /// The marks of the item the running dispatch serves.
    pub(crate) static CURRENT_SECRET: Arc<Vec<String>>;
}

/// Where a running dispatch collects the reply marks a handler notes.
pub(crate) type ReplySink = Arc<Mutex<Vec<String>>>;

tokio::task_local! {
    /// The reply marks the running dispatch's handler has noted so far.
    pub(crate) static REPLY_SECRET: ReplySink;
}

/// Note reply marks — dotted paths into THIS dispatch's reply — for a reply the
/// handler got from elsewhere (a connected kernel's store): the kernel records
/// the reply as [`SHOWN`] at those paths exactly as for `Bundle::reply_secret`,
/// while the caller still gets it whole. A no-op outside a dispatch.
pub fn note_reply_secret(marks: impl IntoIterator<Item = String>) {
    let _ = REPLY_SECRET.try_with(|sink| {
        if let Ok(mut all) = sink.lock() {
            all.extend(marks);
        }
    });
}

/// The well-formed marks among `noted` (non-empty steps, never `type`), each
/// once, after `base`.
pub(crate) fn well_formed(mut base: Vec<String>, noted: &[String]) -> Vec<String> {
    for m in noted {
        if m != "type" && !m.is_empty() && !m.split('.').any(str::is_empty) && !base.contains(m) {
            base.push(m.clone());
        }
    }
    base
}

/// The `secret` marks of the item this dispatch serves — dotted paths into its
/// payload. Empty outside a marked dispatch.
#[must_use]
pub fn current_secret() -> Vec<String> {
    CURRENT_SECRET
        .try_with(|m| m.as_ref().clone())
        .unwrap_or_default()
}

/// The item's marks, or a `bad_arg` refusal for a mark that is not a dotted path
/// into the payload or that marks `type`.
///
/// # Errors
/// The refusal.
pub fn check(marks: &[String]) -> Result<Vec<String>, Value> {
    if let Some(m) = marks
        .iter()
        .find(|m| m.is_empty() || m.split('.').any(str::is_empty))
    {
        return Err(crate::refusal::bad(
            "send",
            "secret",
            &crate::refusal::text("secret.want", &[("got", &fantastic_bundle::quote_str(m))]),
        ));
    }
    if marks.iter().any(|m| m == "type") {
        return Err(crate::refusal::bad(
            "send",
            "secret",
            &crate::refusal::text("secret.type.want", &[]),
        ));
    }
    Ok(marks.to_vec())
}

/// `payload` with every marked value replaced by [`SHOWN`]: BORROWED when no
/// mark names a value the payload holds (nothing to cut), an owned cut only when
/// one does.
#[must_use]
pub fn shown<'a>(payload: &'a Value, marks: &[String]) -> std::borrow::Cow<'a, Value> {
    if !marks.iter().any(|m| hit(payload, m)) {
        return std::borrow::Cow::Borrowed(payload);
    }
    std::borrow::Cow::Owned(shown_owned(payload.clone(), marks))
}

/// [`shown`] of a value the caller owns: the marked values replaced in place.
#[must_use]
pub fn shown_owned(mut out: Value, marks: &[String]) -> Value {
    for mark in marks {
        let mut steps: Vec<&str> = mark.split('.').collect();
        let Some(leaf) = steps.pop() else { continue };
        let mut node = Some(&mut out);
        for key in steps {
            node = node.and_then(|n| match n {
                Value::Array(a) => a.get_mut(key.parse::<usize>().ok()?),
                n => n.get_mut(key),
            });
        }
        if let Some(Value::Object(m)) = node {
            if let Some(v) = m.get_mut(leaf) {
                *v = Value::from(SHOWN);
            }
        }
    }
    out
}

/// Does `mark` name a value `payload` holds — the slot [`shown`] would replace?
fn hit(payload: &Value, mark: &str) -> bool {
    let mut steps: Vec<&str> = mark.split('.').collect();
    let Some(leaf) = steps.pop() else {
        return false;
    };
    let mut node = Some(payload);
    for key in steps {
        node = node.and_then(|n| match n {
            Value::Array(a) => a.get(key.parse::<usize>().ok()?),
            n => n.get(key),
        });
    }
    matches!(node, Some(Value::Object(m)) if m.contains_key(leaf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::borrow::Cow;

    #[test]
    fn shown_borrows_unless_a_mark_hits() {
        // U15: no mark names a value the payload holds — the payload itself
        let p = json!({"type": "set", "a": {"b": 1}, "k": "v"});
        for marks in [
            vec![],
            vec!["x".to_string()],
            vec!["a.c".to_string(), "k.z".to_string()],
        ] {
            match shown(&p, &marks) {
                Cow::Borrowed(v) => assert!(std::ptr::eq(v, &p)),
                Cow::Owned(v) => panic!("{marks:?} cut {v}"),
            }
        }
        // a hit — its own cut, the payload untouched
        match shown(&p, &["a.b".to_string(), "k".to_string()]) {
            Cow::Owned(v) => assert_eq!(v, json!({"type": "set", "a": {"b": SHOWN}, "k": SHOWN})),
            Cow::Borrowed(_) => panic!("a hit must cut"),
        }
        assert_eq!(p["k"], "v");
        // a null value is a value: it is shown too
        let n = json!({"k": null});
        assert_eq!(
            shown(&n, &["k".to_string()]).into_owned(),
            json!({"k": SHOWN})
        );
    }
}
