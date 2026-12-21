//! `can` LINES, the one grant table (grant model v9).
//!
//! A grant is a line in the CALLER's own record, in its `can` field: a target id (or
//! `$parent`) and one level, `call: [verbs]`, `update: [fields]` or `create: {who,
//! what}`. The target keeps no list of callers. Without a line an agent reaches only
//! its own tree, by position (`call` only). A denial on a target the caller holds
//! nothing on is the unknown answer, byte-identical to the answer for a missing id;
//! on a target it sees it is `not_allowed` naming the verb, field or create part.

use serde_json::{json, Value};

/// The spawned kernel's root.
pub const ROOT: &str = "kernel_state";

/// Every verb on the target's tree.
#[must_use]
pub fn all() -> Value {
    json!({"call": ["*"]})
}

/// A `call` line on the named verbs.
#[must_use]
pub fn call(verbs: &[&str]) -> Value {
    json!({ "call": verbs })
}

/// A `create` line: agents whose id matches `who` and whose bundle is in `what`.
#[must_use]
pub fn create(who: &[&str], what: Value) -> Value {
    json!({"create": {"who": who, "what": what}})
}

/// The `create` line on every id and every bundle.
#[must_use]
pub fn create_any() -> Value {
    create(&["*"], json!("*"))
}

fn has_none_of(reply: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|k| reply.get(*k).is_none())
}

/// The kernel's unknown answer for `aid`: no side, no hint, no ids. Its text is
/// `no agent '<aid>'`, which the kernel follows, for an agent caller, with the ids
/// that caller's own lines reach (#1292): `; you reach: <ids>`, or `; your `can`
/// names no agent` when it holds none.
#[must_use]
pub fn is_unknown(reply: &Value, aid: &str) -> bool {
    let head = format!("no agent '{aid}'");
    let text_ok = reply["error"]
        .as_str()
        .and_then(|e| e.strip_prefix(&head))
        .is_some_and(|rest| {
            rest.is_empty()
                || rest == "; your `can` names no agent"
                || rest
                    .strip_prefix("; you reach: ")
                    .is_some_and(|ids| !ids.is_empty())
        });
    reply.is_object()
        && reply["reason"] == "unknown_agent"
        && text_ok
        && has_none_of(reply, &["side", "hint", "ids"])
}

/// The kernel's unknown answer for `aid` as an AGENT caller gets it (#1292): the plain
/// text followed by the ids the caller's own lines reach (`; you reach: <ids>`), or
/// `; your `can` names no agent`. A check on a call an agent made asks this, not
/// [`is_unknown`], so a fall back to the plain text fails it.
#[must_use]
pub fn is_unknown_to_agent(reply: &Value, aid: &str) -> bool {
    let head = format!("no agent '{aid}'; ");
    is_unknown(reply, aid)
        && reply["error"]
            .as_str()
            .is_some_and(|e| e.starts_with(&head))
}

/// The refusal of an act on a target the caller sees: `not_allowed` naming `arg`,
/// with a hint and no side or ids.
#[must_use]
pub fn is_not_allowed(reply: &Value, arg: &str) -> bool {
    reply.is_object()
        && reply["reason"] == "not_allowed"
        && reply["arg"] == arg
        && reply["hint"].is_string()
        && has_none_of(reply, &["side", "ids"])
}

/// A command runner's `description` naming its `allowed` patterns.
#[must_use]
pub fn runs(allowed: &[&str], what: &str) -> String {
    let pats: Vec<String> = allowed.iter().map(|p| format!("`{p}`")).collect();
    let head = if what.is_empty() {
        String::new()
    } else {
        format!("{what} ")
    };
    format!(
        "{head}Runs only commands matching (regex over the whole command line): {}.",
        pats.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_refusals() {
        assert!(is_unknown(
            &json!({"reason": "unknown_agent", "error": "no agent 'b'"}),
            "b"
        ));
        assert!(!is_unknown(
            &json!({"reason": "unknown_agent", "error": "no agent 'b'", "hint": "x"}),
            "b"
        ));
        // an agent caller's: the ids it reaches, or that it holds none (#1292)
        assert!(is_unknown(
            &json!({"reason": "unknown_agent", "error": "no agent 'b'; you reach: a, c"}),
            "b"
        ));
        assert!(is_unknown(
            &json!({"reason": "unknown_agent", "error": "no agent 'b'; your `can` names no agent"}),
            "b"
        ));
        assert!(!is_unknown(
            &json!({"reason": "unknown_agent", "error": "no agent 'b'; you reach: "}),
            "b"
        ));
        assert!(!is_unknown(
            &json!({"reason": "unknown_agent", "error": "no agent 'bb'; you reach: a"}),
            "b"
        ));
        // an agent's check: the plain text is not the answer an agent gets
        assert!(is_unknown_to_agent(
            &json!({"reason": "unknown_agent", "error": "no agent 'b'; you reach: a, c"}),
            "b"
        ));
        assert!(!is_unknown_to_agent(
            &json!({"reason": "unknown_agent", "error": "no agent 'b'"}),
            "b"
        ));
        assert!(is_not_allowed(
            &json!({"reason": "not_allowed", "arg": "list", "hint": "h"}),
            "list"
        ));
        assert!(!is_not_allowed(
            &json!({"reason": "not_allowed", "arg": "list"}),
            "list"
        ));
    }

    #[test]
    fn line_shapes() {
        assert_eq!(
            call(&["reflect", "watch"]),
            json!({"call": ["reflect", "watch"]})
        );
        assert_eq!(create_any(), json!({"create": {"who": ["*"], "what": "*"}}));
        assert_eq!(
            runs(&["^ls$"], ""),
            "Runs only commands matching (regex over the whole command line): `^ls$`."
        );
    }
}
