//! The ONE shape every refused call answers with.
//!
//! Without one shape a caller —
//! human, LLM, or another runtime — has to know which verb it called to know
//! which shape comes back, and a machine cannot branch on the failure at all
//! without string-matching the prose.
//!
//! So: one object, one machine field, one human field.
//!
//! ```text
//! {"error":  "<one line a person reads>",
//!  "reason": "<code a machine branches on>",
//!  "hint":   "<what to do instead>",    // optional but strongly encouraged
//!  ...extra}                            // facts specific to this refusal
//! ```
//!
//! The machine field is `reason`, which ALREADY EXISTS — the call gate and every
//! io leg answer `reason:"unauthorized"`, and the relay bundle answers its own
//! transport codes there. Nothing is renamed. What was actually missing is that
//! most refusals carried no machine field at all: `{"error": "create_agent:
//! handler_module required"}` could only be branched on by matching prose.
//!
//! The set is CLOSED — a new code is a deliberate addition here, not an ad-hoc
//! string at a call site.
//!
//! The `hint` is not decoration: a model that copies a literal placeholder like
//! `<id>` out of a prompt example and receives a bare `{"error": "no agent
//! '<id>'"}` repeats it without ever correcting — the error states a fact and
//! withholds every fact that would repair it. A refusal
//! that cannot be acted on costs the same as no reply.

use crate::texts::Texts;
use fantastic_bundle::quote_str;
use serde_json::{Map, Value};

#[cfg(any(test, feature = "test-support"))]
pub mod check;

/// The kernel's refusal and error texts (`refusal/res/refusals.txt`).
pub static TEXTS: Texts = Texts::new(include_str!("refusal/res/refusals.txt"));

/// The kernel text `key` with its parameters filled ([`Texts::render`]).
#[must_use]
pub fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// The call gate said no (carries `side`).
pub const UNAUTHORIZED: &str = "unauthorized";
/// No agent by that id (carries `agents`).
pub const UNKNOWN_AGENT: &str = "unknown_agent";
/// A required argument was absent (carries `arg`).
pub const MISSING_ARG: &str = "missing_arg";
/// Present but the wrong type or value (carries `arg`).
pub const BAD_ARG: &str = "bad_arg";
/// The bundle's own `validate_meta` refused.
pub const INVALID_META: &str = "invalid_meta";
/// `delete_lock` (carries `id`).
pub const LOCKED: &str = "locked";
/// Right verb, wrong agent — kernel verbs are root-only.
pub const NOT_HERE: &str = "not_here";
/// An id that is already taken (carries `id`).
pub const EXISTS: &str = "exists";
/// The agent has no such verb (carries `verb`).
pub const UNHANDLED: &str = "unhandled";
/// The named THING is absent — a path, a job, a key. NOT `unknown_agent`: the
/// agent answered, and what it was asked for is not there. Every bundle
/// that needs it (exec_bridge's `no job`, the file bundles' missing path)
/// answers with this code, so a caller branching on `reason` always matches.
pub const NOT_FOUND: &str = "not_found";

// Transport codes — a leg that could not carry the call at all. Owned by the
// bridge/relay bundles; listed here because they share the field, and a caller
// branching on `reason` must be able to see the whole vocabulary in one place.

/// The leg has no live connection.
pub const NOT_CONNECTED: &str = "not_connected";
/// The leg failed mid-carry.
pub const TRANSPORT_ERROR: &str = "transport_error";
/// The leg closed under the call.
pub const TRANSPORT_CLOSED: &str = "transport_closed";
/// The call outlived its deadline.
pub const TIMEOUT: &str = "timeout";

/// The kernel is stopping; no new roots are accepted.
pub const DRAINING: &str = "draining";
/// `watch`: the watcher has no registered inbox, so nothing would read what is
/// mirrored there. Registering a consumer is what `watch` requires, not what it
/// does.
pub const NO_CONSUMER: &str = "no_consumer";

// Bundle codes — the generic kinds bundles refuse with. Listed here because the
// set is closed and a caller branches on `reason` across every bundle.

/// A spawn or quota past a configured limit (carries `scope`, `role`, `running`, `max`).
pub const LIMIT: &str = "limit";
/// The caller does not hold what it tried: a verb, a field, a create or a line it
/// tried to grant (carries `arg`). Answered only where the caller can see the
/// target; elsewhere the answer is `unknown_agent`.
pub const NOT_ALLOWED: &str = "not_allowed";
/// A grant could not be written; the whole operation is undone.
pub const GRANT_FAILED: &str = "grant_failed";
/// A card names a tier the registry does not have (carries `tier`).
pub const UNKNOWN_TIER: &str = "unknown_tier";
/// A tier is present but unusable.
pub const BAD_TIER: &str = "bad_tier";
/// The kernel has no root.
pub const NO_ROOT: &str = "no_root";
/// The caller was not spawned by this registry.
pub const NOT_SPAWNED: &str = "not_spawned";
/// The bundle's record lacks the config that turns it on.
pub const DISABLED: &str = "disabled";
/// The backing store refused or failed the call (carries `store_error`, `store_reason`).
pub const STORE_REFUSED: &str = "store_refused";
/// The task already has a holder.
pub const ALREADY_HELD: &str = "already_held";
/// The task has no holder.
pub const NOT_HELD: &str = "not_held";
/// The named agent is not the caller or one of its descendants.
pub const NOT_IN_SUBTREE: &str = "not_in_subtree";

/// The closed set. Each names a KIND of refusal, not a call site — two verbs
/// that fail for the same reason share a code, and a caller branches on the code.
pub const CODES: [&str; 28] = [
    UNAUTHORIZED,
    UNKNOWN_AGENT,
    MISSING_ARG,
    BAD_ARG,
    INVALID_META,
    LOCKED,
    NOT_HERE,
    EXISTS,
    UNHANDLED,
    NOT_FOUND,
    NOT_CONNECTED,
    TRANSPORT_ERROR,
    TRANSPORT_CLOSED,
    TIMEOUT,
    DRAINING,
    NO_CONSUMER,
    LIMIT,
    NOT_ALLOWED,
    GRANT_FAILED,
    UNKNOWN_TIER,
    BAD_TIER,
    NO_ROOT,
    NOT_SPAWNED,
    DISABLED,
    STORE_REFUSED,
    ALREADY_HELD,
    NOT_HELD,
    NOT_IN_SUBTREE,
];

/// Build the one refusal shape.
///
/// `code` must be one of [`CODES`] — an unknown code is a programming error and
/// PANICS. The point of a closed set is that it cannot quietly grow at a call
/// site; an unknown code is a debug-visible
/// panic rather than a silently-wrong wire shape.
#[must_use]
pub fn refusal(code: &str, error: impl Into<String>) -> Value {
    assert!(
        CODES.contains(&code),
        "unknown refusal code {code:?}; one of {CODES:?}"
    );
    let mut out = Map::new();
    out.insert("error".to_string(), Value::String(error.into()));
    out.insert("reason".to_string(), Value::String(code.to_string()));
    Value::Object(out)
}

/// The error text of a reply, or `None` when the reply carries no `error`.
/// A string `error` is returned as is (any other JSON shape as its JSON text);
/// a string `message` is appended as `: {message}`.
#[must_use]
pub fn error_text(reply: &Value) -> Option<String> {
    let e = reply
        .get("error")
        .filter(|e| !e.is_null() && e.as_str() != Some(""))?;
    let mut s = e
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| e.to_string());
    if let Some(m) = reply.get("message").and_then(Value::as_str) {
        s = format!("{s}: {m}");
    }
    Some(s)
}

/// Does the reply carry an `error` (present, not null, not empty text)?
#[must_use]
pub fn is_refused(reply: &Value) -> bool {
    error_text(reply).is_some()
}

/// `refusal`, plus `hint` — what to do instead. Prefer this over the bare form
/// wherever a repair exists: a refusal that cannot be acted on costs the same as
/// no reply.
#[must_use]
pub fn refusal_hint(code: &str, error: impl Into<String>, hint: impl Into<String>) -> Value {
    let mut v = refusal(code, error);
    with(&mut v, "hint", Value::String(hint.into()));
    v
}

/// Add one fact to a refusal. Facts specific to this refusal ride at the top
/// level beside `reason` — a caller reads `arg`/`side`/`id` without unwrapping.
pub fn with(target: &mut Value, key: &str, value: Value) {
    if let Some(obj) = target.as_object_mut() {
        obj.insert(key.to_string(), value);
    }
}

/// The one reserved agent id — the operator's name (send target, store identity).
pub const RESERVED_ID: &str = "kernel";

/// `<verb>: <arg> required` — the commonest refusal, spelled once.
#[must_use]
pub fn missing(verb: &str, arg: &str) -> Value {
    let mut v = refusal(
        MISSING_ARG,
        text("missing_arg", &[("verb", verb), ("arg", arg)]),
    );
    with(&mut v, "arg", Value::String(arg.to_string()));
    v
}

/// Present but unusable — say what was WANTED, not just that it was wrong.
#[must_use]
pub fn bad(verb: &str, arg: &str, want: &str) -> Value {
    let mut v = refusal(
        BAD_ARG,
        text("bad_arg", &[("verb", verb), ("arg", arg), ("want", want)]),
    );
    with(&mut v, "arg", Value::String(arg.to_string()));
    v
}

/// Right verb, wrong agent. Kernel verbs act on the TREE, so the agent named is
/// the OPERAND, not the actor — the refusal says where to send it instead.
///
/// A fixed sentence, plus the machine field `verb` — so a caller can branch on
/// the code and learn
/// WHICH verb it had misaddressed without parsing the sentence.
#[must_use]
pub fn not_here(verb: &str, id: &str) -> Value {
    let mut v = refusal_hint(
        NOT_HERE,
        text("not_here", &[("verb", verb), ("id", id)]),
        text("not_here.hint", &[]),
    );
    with(&mut v, "verb", Value::String(verb.to_string()));
    v
}

/// The caller sees the target, but its lines do not hold what it asked: `arg`
/// names the verb, the field, or what a create lacked (`handler_module`, `id`);
/// `hint` says what to do instead.
#[must_use]
pub fn not_allowed(arg: &str, error: impl Into<String>, hint: impl Into<String>) -> Value {
    let mut v = refusal_hint(NOT_ALLOWED, error, hint);
    with(&mut v, "arg", Value::String(arg.to_string()));
    v
}

/// The reply for an id that names no agent — `error` and `reason`, no id index.
///
/// The one shape is also the answer for any act on an agent the caller cannot
/// see (it holds nothing on it), so it names nothing the caller could not
/// already see: it carries no live ids and no count. This is the answer when no
/// agent asked (the operator, kernel bookkeeping); an agent caller gets
/// [`unknown_agent_reaching`].
///
/// This is NOT a repair and NOT a fallback — the call still fails, exactly once,
/// by the one path.
#[must_use]
pub fn unknown_agent(agent_id: &str) -> Value {
    unknown_with(
        agent_id,
        text("unknown_agent", &[("id", &quote_str(agent_id))]),
    )
}

/// The unknown answer to an AGENT caller (#1292): [`unknown_agent`], whose text
/// also names `reach`, the ids the caller's own `can` lines name, so a caller that
/// guessed an id recovers in one step instead of a round of reflects. `reach` is
/// read off the CALLER alone, never off the id it named, so the answer stays the
/// same bytes whether that id is missing or only hidden from it. Text only: the
/// fields are [`unknown_agent`]'s.
#[must_use]
pub fn unknown_agent_reaching(agent_id: &str, reach: &[String]) -> Value {
    let quoted = quote_str(agent_id);
    let error = if reach.is_empty() {
        text("unknown_agent.reach_none", &[("id", &quoted)])
    } else {
        text(
            "unknown_agent.reach",
            &[("id", &quoted), ("ids", &reach.join(", "))],
        )
    };
    unknown_with(agent_id, error)
}

/// The `unknown_agent` refusal with `error`, and the placeholder hint when
/// `agent_id` is one.
fn unknown_with(agent_id: &str, error: String) -> Value {
    let mut v = refusal(UNKNOWN_AGENT, error);
    // An id wrapped in angle brackets is structurally a SLOT, not a name — no id
    // this kernel mints can contain them (`{bundle}_{hex6}` or a bundle name), so
    // this costs no guessing.
    if agent_id.starts_with('<') && agent_id.ends_with('>') {
        with(
            &mut v,
            "hint",
            Value::String(text(
                "unknown_agent.placeholder_hint",
                &[("id", &quote_str(agent_id))],
            )),
        );
    }
    v
}

#[cfg(test)]
#[path = "refusal/tests.rs"]
mod tests;
