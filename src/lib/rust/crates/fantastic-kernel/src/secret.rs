//! SECRET MARKS on a send item.
//!
//! An item may carry `secret: ["<dotted path>", ...]` — paths INTO its payload
//! (`"fields.api_key"`; a step into a list is its position, `"items.0.key"`). The handler gets the payload as sent; everything the
//! kernel keeps or shows of the call — the call row, the state stream's
//! `payload`/`summary`, the inbox mirrors to watchers — carries it AS SHOWN:
//! each marked value replaced by [`SHOWN`]. A path that runs into a text (an object
//! that came as its JSON text) hides that text whole; one naming nothing is skipped;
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

/// Whether `mark` names the verb, or a path into it: a call's verb is always shown.
fn marks_type(mark: &str) -> bool {
    mark.split('.').next() == Some("type")
}

/// The well-formed marks among `noted` (non-empty steps, never `type`), each
/// once, after `base`.
pub(crate) fn well_formed(mut base: Vec<String>, noted: &[String]) -> Vec<String> {
    for m in noted {
        if !marks_type(m) && !m.split('.').any(str::is_empty) && !base.contains(m) {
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
    if marks.iter().any(|m| marks_type(m)) {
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
    if !marks.iter().any(|m| named(payload, m).is_some()) {
        return std::borrow::Cow::Borrowed(payload);
    }
    std::borrow::Cow::Owned(shown_owned(payload.clone(), marks))
}

/// [`shown`] of a value the caller owns: the marked values replaced in place.
#[must_use]
pub fn shown_owned(mut out: Value, marks: &[String]) -> Value {
    for mark in marks {
        let Some(path) = named(&out, mark) else {
            continue;
        };
        let slot = path.split('.').try_fold(&mut out, |n, key| match n {
            Value::Array(a) => a.get_mut(key.parse::<usize>().ok()?),
            n => n.get_mut(key),
        });
        if let Some(slot) = slot {
            *slot = Value::from(SHOWN);
        }
    }
    out
}

/// The path of the value [`shown`] replaces for `mark`: the whole mark when `payload` holds
/// that field, the part of it that ends at a text when it runs into one; `None` when it
/// names nothing.
fn named<'m>(payload: &Value, mark: &'m str) -> Option<&'m str> {
    let (mut node, mut end) = (payload, 0);
    for key in mark.split('.') {
        end += key.len();
        let last = end == mark.len();
        node = match node {
            Value::Object(m) => m.get(key)?,
            Value::Array(a) if !last => a.get(key.parse::<usize>().ok()?)?,
            _ => return None,
        };
        if last || node.is_string() {
            return Some(&mark[..end]);
        }
        end += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::borrow::Cow;

    #[test]
    fn no_mark_names_the_verb_or_a_path_into_it() {
        let marks = |all: &[&str]| all.iter().map(|m| (*m).to_string()).collect::<Vec<_>>();
        for bad in ["type", "type.x", "type.x.y", "", "a..b"] {
            assert_eq!(
                check(&marks(&["k", bad])).unwrap_err()["arg"],
                "secret",
                "{bad}"
            );
            assert_eq!(
                well_formed(marks(&["k"]), &marks(&[bad])),
                marks(&["k"]),
                "{bad}"
            );
        }
        let fine = marks(&["types", "a.type", "a.b"]);
        assert_eq!(check(&fine).unwrap(), fine);
        assert_eq!(well_formed(Vec::new(), &fine), fine);
    }

    #[test]
    fn shown_borrows_unless_a_mark_hits() {
        // U15: no mark names a value the payload holds — the payload itself
        let p = json!({"type": "set", "a": {"b": 1}, "k": "v"});
        for marks in [
            vec![],
            vec!["x".to_string()],
            vec!["a.c".to_string(), "a.b.z".to_string()],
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
        // a path that runs into a text hides the text, one that ends at a list's place or
        // runs into any other value names nothing
        let t = json!({"a": "{\"b\":1}", "l": [{"k": "v"}, "x"], "n": 7});
        let marks = ["a.b", "a.c.d", "l.0.k", "l.1", "n.z"].map(String::from);
        assert_eq!(
            shown(&t, &marks).into_owned(),
            json!({"a": SHOWN, "l": [{"k": SHOWN}, "x"], "n": 7})
        );
        // a null value is a value: it is shown too
        let n = json!({"k": null});
        assert_eq!(
            shown(&n, &["k".to_string()]).into_owned(),
            json!({"k": SHOWN})
        );
    }
}
