//! The one refusal shape — the CLOSED code set and the facts each carries.

use super::*;

#[test]
fn every_refusal_carries_both_fields() {
    let v = refusal(MISSING_ARG, "create_agent: parent_id required");
    assert_eq!(v["error"], "create_agent: parent_id required");
    assert_eq!(v["reason"], "missing_arg");
    // Nothing else unless asked for — `hint`/`see` are opt-in.
    assert_eq!(v.as_object().unwrap().len(), 2);
}

#[test]
#[should_panic(expected = "unknown refusal code")]
fn an_unknown_code_is_a_programming_error() {
    // The point of a closed set is that it cannot quietly grow at a call site.
    let _ = refusal("made_up_code", "nope");
}

#[test]
fn missing_and_bad_name_the_argument() {
    let m = missing("create_agent", "parent_id");
    assert_eq!(m["reason"], "missing_arg");
    assert_eq!(m["arg"], "parent_id");
    assert_eq!(m["error"], "create_agent: parent_id required");

    let b = bad("send", "timeout", "a positive number");
    assert_eq!(b["reason"], "bad_arg");
    assert_eq!(b["arg"], "timeout");
    assert_eq!(b["error"], "send: timeout must be a positive number");
}

#[test]
fn not_here_points_at_the_root() {
    let v = not_here("create_agent", "some_child");
    assert_eq!(v["reason"], "not_here");
    // THE WORDS ARE FIXED. One code must not mean two sentences.
    assert_eq!(
        v["error"],
        "create_agent is a kernel verb — some_child does not answer it"
    );
    // The fix is IN the refusal — the operand/target confusion is the whole
    // reason this code exists.
    assert!(v["hint"].as_str().unwrap().contains("kernel"));
    assert!(v["hint"].as_str().unwrap().contains("`parent_id` / `id`"));
    // The machine field: which verb was misaddressed, without parsing prose.
    assert_eq!(v["verb"], "create_agent");
}

#[test]
fn unknown_agent_carries_no_index() {
    // The one shape is also the no-level answer: it names no live id and no
    // count, so a caller learns nothing it cannot already see.
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    let v = unknown_agent("typo");
    assert_eq!(v["reason"], "unknown_agent");
    assert_eq!(keys(&v), ["error", "reason"]);
    // A placeholder id adds the hint, and only the hint.
    let p = unknown_agent("<id>");
    assert_eq!(keys(&p), ["error", "reason", "hint"]);
    assert!(p["hint"].as_str().unwrap().contains("PLACEHOLDER"));
}

#[test]
fn unknown_agent_reaching_names_the_ids_and_adds_no_field() {
    // #1292: an agent caller's unknown answer names the ids its lines reach, as
    // text; the fields stay the plain answer's.
    let reach: Vec<String> = [
        "worker_exec",
        "worker_files",
        "provider",
        "memory",
        "lead ($parent)",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let v = unknown_agent_reaching("FILES", &reach);
    assert_eq!(
        v,
        serde_json::json!({
            "error": "no agent 'FILES'; you reach: worker_exec, worker_files, provider, memory, lead ($parent)",
            "reason": "unknown_agent",
        })
    );
    // none reached: said so, not an empty list
    assert_eq!(
        unknown_agent_reaching("FILES", &[])["error"],
        "no agent 'FILES'; your `can` names no agent"
    );
    // a placeholder keeps its hint, and only the hint
    let p = unknown_agent_reaching("<id>", &reach);
    let keys: Vec<&String> = p.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["error", "reason", "hint"]);
    assert_eq!(p["hint"], unknown_agent("<id>")["hint"]);
}

#[test]
fn extra_facts_ride_at_the_top_level() {
    let mut v = refusal(UNAUTHORIZED, "a may not call \"b\" on c");
    with(&mut v, "side", serde_json::json!("egress"));
    // A caller reads `side` beside `reason`, never nested.
    assert_eq!(v["side"], "egress");
    assert_eq!(v["reason"], "unauthorized");
}

// ─── repr spelling, not Debug ───────────────────────────────

#[test]
fn quote_str_spells_each_value_exactly() {
    // The kernel's refusal texts are byte-exact: the `!r` spelling
    // prefers SINGLE quotes and `{:?}` always uses double ones, so the
    // two spellings would say different sentences on the same refusal.
    assert_eq!(quote_str("ghost"), "'ghost'");
    // Double quotes only when the text carries a `'` and no `"`.
    assert_eq!(quote_str("it's"), "\"it's\"");
    assert_eq!(quote_str("both'\""), "'both\\'\"'");
    // `\t`/`\r`/`\n` escape; `é` stays raw (Debug would emit `\u{e9}`).
    assert_eq!(quote_str("a\tb\r\n"), "'a\\tb\\r\\n'");
    assert_eq!(quote_str("café"), "'café'");
}

#[test]
fn unknown_agent_error_quotes_the_id_with_single_quotes() {
    // `no agent 'ghost'` (repr quoting) — never Debug's `no agent
    // "ghost"`.
    let v = unknown_agent("ghost");
    assert_eq!(v["error"], "no agent 'ghost'");
    // Same helper behind the placeholder hint.
    let p = unknown_agent("<id>");
    assert_eq!(
        p["hint"],
        "'<id>' is a PLACEHOLDER from an example, not an id."
    );
}

#[test]
fn the_declared_id_pattern_refuses_the_unsafe_and_accepts_colons() {
    use crate::verbs::check_agent_id;
    let refused = |id: &str| check_agent_id("create_agent", "id", id).is_err();
    // An all-digit id reads as a MESSAGE ID in prompt text; names are words.
    assert!(refused("123"));
    // …but a digit-LED name is not all digits.
    assert!(!refused("1a"));
    // `:` is legal.
    assert!(!refused("ai:7f"));
    // separators, traversal, hidden, foreign `guid|agent`, empty
    for bad in ["../x", "a/b", "a\\b", "a..b", ".hidden", "a|b", ""] {
        assert!(refused(bad), "{bad:?}");
    }
    assert!(!refused("kernel_notes"));
    // the refusal names the verb and the argument
    let v = check_agent_id("create_agent", "id", "../x").unwrap_err();
    assert_eq!(v["reason"], "bad_arg");
    assert_eq!(v["arg"], "id");
}

/// Every builder's KEY ORDER, as text —
/// `preserve_order` makes it part of the wire, and `Value` equality ignores it.
#[test]
fn every_builder_serializes_in_a_fixed_key_order() {
    let s = |v: Value| serde_json::to_string(&v).unwrap();
    assert_eq!(
        s(refusal(BAD_ARG, "x: y")),
        r#"{"error":"x: y","reason":"bad_arg"}"#
    );
    assert_eq!(
        s(refusal_hint(NOT_FOUND, "x: y", "do z")),
        r#"{"error":"x: y","reason":"not_found","hint":"do z"}"#
    );
    assert_eq!(
        s(missing("create_agent", "parent_id")),
        r#"{"error":"create_agent: parent_id required","reason":"missing_arg","arg":"parent_id"}"#
    );
    assert_eq!(
        s(bad("send", "timeout", "a positive number")),
        r#"{"error":"send: timeout must be a positive number","reason":"bad_arg","arg":"timeout"}"#
    );
    let mut v = refusal_hint(BAD_ARG, "e", "h");
    with(&mut v, "arg", Value::String("a".into()));
    assert_eq!(
        s(v),
        r#"{"error":"e","reason":"bad_arg","hint":"h","arg":"a"}"#
    );
    assert_eq!(
        s(unknown_agent("ghost")),
        r#"{"error":"no agent 'ghost'","reason":"unknown_agent"}"#
    );
    assert_eq!(
        s(unknown_agent("<id>")),
        r#"{"error":"no agent '<id>'","reason":"unknown_agent","hint":"'<id>' is a PLACEHOLDER from an example, not an id."}"#
    );
}

#[test]
fn new_bundle_codes_are_in_closed_set() {
    for code in [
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
    ] {
        assert!(CODES.contains(&code), "{code}");
        assert_eq!(
            refusal(code, "x"),
            serde_json::json!({"error": "x", "reason": code})
        );
    }
    assert_eq!(CODES.len(), 28);
}

#[test]
fn error_text_reads_the_error_and_appends_the_message() {
    assert_eq!(error_text(&serde_json::json!({"ok": true})), None);
    assert_eq!(
        error_text(&serde_json::json!({"error": "boom"})).as_deref(),
        Some("boom")
    );
    assert_eq!(
        error_text(&serde_json::json!({"error": "boom", "message": "why"})).as_deref(),
        Some("boom: why")
    );
    assert_eq!(
        error_text(&serde_json::json!({"error": 7})).as_deref(),
        Some("7")
    );
}
