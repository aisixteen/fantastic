//! The ONE validation engine (issue #642) states what declarations need: a map of
//! declared objects (`additionalProperties` as a schema), a `pattern` on text, and a
//! declared default the engine applies and `reflect` shows; and a running program
//! declares its verbs at runtime (`DynRegistry`), checked by the same engine.

use fantastic_kernel::verbs::{self, validate, Row};
use fantastic_kernel::{DynRegistry, DynVerb, Verb};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// One route of a web agent.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// The agent the route reaches.
    pub target: String,
    /// How many seconds to wait.
    #[serde(default = "sixty")]
    pub wait: u32,
}
fn sixty() -> u32 {
    60
}

/// Declare routes and a store reference.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Wire {
    /// Routes by name.
    pub routes: BTreeMap<String, Route>,
    /// A plain map of text.
    pub labels: Option<BTreeMap<String, String>>,
    /// A store reference: a lowercase word.
    #[schemars(regex(pattern = "^[a-z]+$"))]
    pub store: String,
    /// The host to bind.
    #[serde(default = "loopback")]
    pub host: String,
    /// An optional count, no default.
    pub limit: Option<u32>,
}
fn loopback() -> String {
    "127.0.0.1".to_string()
}

static WIRE: Verb = Verb::of::<Wire>("wire", &fantastic_kernel::test_support::NO_TEXTS);

fn call(v: Value) -> Result<Value, Value> {
    validate("wire", WIRE.schema(), &v)
}

fn refusal(v: Value) -> Value {
    call(v).expect_err("refused")
}

#[test]
fn a_map_of_declared_objects_is_checked_entry_by_entry() {
    let ok = call(json!({"type":"wire","store":"abc",
        "routes":{"a":{"target":"x"},"b":{"target":"y","wait":5}}}))
    .unwrap();
    assert_eq!(ok["routes"]["b"]["wait"], 5);

    // a number given as text, in an entry of the map
    let ok = call(json!({"type":"wire","store":"abc",
        "routes":{"a":{"target":"7","wait":"3"}}}))
    .unwrap();
    assert_eq!(ok["routes"]["a"], json!({"target":"7","wait":3}));

    let r = refusal(json!({"type":"wire","store":"abc","routes":{"a":{"wait":1}}}));
    assert_eq!(r["reason"], "missing_arg");
    assert_eq!(r["arg"], "routes.a.target");

    let r = refusal(json!({"type":"wire","store":"abc","routes":{"a":{"target":"x","extra":1}}}));
    assert_eq!(r["reason"], "bad_arg");
    assert_eq!(r["arg"], "routes.a.extra");

    let r =
        refusal(json!({"type":"wire","store":"abc","routes":{"a":{"target":"x","wait":"long"}}}));
    assert_eq!(r["arg"], "routes.a.wait");
    assert!(r["error"].as_str().unwrap().contains("must be int"));

    // an entry that is not an object at all
    let r = refusal(json!({"type":"wire","store":"abc","routes":{"a":"x"}}));
    assert_eq!(r["arg"], "routes.a");
    assert!(r["error"].as_str().unwrap().contains("must be object"));
}

#[test]
fn a_map_of_scalars_checks_each_value_type() {
    let ok = call(json!({"type":"wire","store":"abc","routes":{},"labels":{"k":"v"}}));
    assert!(ok.is_ok());
    let r = refusal(json!({"type":"wire","store":"abc","routes":{},"labels":{"k":5}}));
    assert_eq!(r["arg"], "labels.k");
    assert!(r["error"].as_str().unwrap().contains("must be string"));
    // the map itself must be an object
    let r = refusal(json!({"type":"wire","store":"abc","routes":[]}));
    assert_eq!(r["arg"], "routes");
}

#[test]
fn a_pattern_on_text_is_enforced_and_shown() {
    assert!(call(json!({"type":"wire","store":"abc","routes":{}})).is_ok());
    for bad in ["ABC", "a1", "", "a b"] {
        let r = refusal(json!({"type":"wire","store":bad,"routes":{}}));
        assert_eq!(r["arg"], "store", "{bad:?}");
    }
    let r = refusal(json!({"type":"wire","store":"a1","routes":{}}));
    assert!(r["error"].as_str().unwrap().contains("matching /^[a-z]+$/"));
}

#[test]
fn a_declared_default_is_applied_by_the_engine_and_shown() {
    let ok = call(json!({"type":"wire","store":"abc",
        "routes":{"a":{"target":"x"}}}))
    .unwrap();
    assert_eq!(ok["host"], "127.0.0.1");
    // nested: the default of an entry of a map
    assert_eq!(ok["routes"]["a"]["wait"], 60);
    // a value the call gave is kept
    let ok = call(json!({"type":"wire","store":"abc","routes":{},"host":"0.0.0.0"})).unwrap();
    assert_eq!(ok["host"], "0.0.0.0");
    // no default declared: nothing is invented
    assert!(ok.get("limit").is_none());

    let row = Row {
        name: "wire",
        schema: WIRE.schema(),
    };
    let line = verbs::line(&row);
    assert!(
        line.contains("host:string (default \"127.0.0.1\")"),
        "{line}"
    );
    assert!(line.contains("routes:map[object] (req)"), "{line}");
    assert!(
        line.contains("store:string matching /^[a-z]+$/ (req)"),
        "{line}"
    );
    let d = verbs::detail(&row);
    assert!(d.contains("labels:map[string]?"), "{d}");
}

#[test]
fn defaults_are_applied_only_to_a_call_that_passed() {
    let r = refusal(json!({"type":"wire","store":"ABC","routes":{}}));
    assert_eq!(r["reason"], "bad_arg");
}

const PROGRAM_VERBS: &[&[Verb]] = &[];

#[test]
fn a_running_program_declares_verbs_the_same_engine_checks() {
    let reg = DynRegistry::new();
    assert!(reg.of("a1").is_empty());
    reg.declare(
        "a1",
        &json!([
            {"name":"say","description":"Say a thing. More.",
             "inputSchema":{"type":"object","properties":{"text":{"type":"string"},
                "n":{"type":"integer","default":2}},"required":["text"]}},
            {"name":"stop","inputSchema":{"additionalProperties":false}}
        ]),
        PROGRAM_VERBS,
    )
    .unwrap();
    let dynamic = reg.of("a1");
    assert_eq!(
        dynamic.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
        ["say", "stop"]
    );
    // other agents have none
    assert!(reg.of("a2").is_empty());

    let say: &DynVerb = &dynamic[0];
    let ok = validate("say", &say.schema, &json!({"type":"say","text":"hi"})).unwrap();
    assert_eq!(ok, json!({"text":"hi","n":2}));
    let r = validate("say", &say.schema, &json!({"type":"say"})).unwrap_err();
    assert_eq!(r["reason"], "missing_arg");
    let r = validate("say", &say.schema, &json!({"type":"say","text":1})).unwrap_err();
    assert_eq!(r["reason"], "bad_arg");
    let r = validate("stop", &dynamic[1].schema, &json!({"type":"stop","x":1})).unwrap_err();
    assert_eq!(r["arg"], "x");

    // a later declaration REPLACES the list; forget drops it
    reg.declare(
        "a1",
        &json!([{"name":"only","inputSchema":{}}]),
        PROGRAM_VERBS,
    )
    .unwrap();
    assert_eq!(reg.of("a1").len(), 1);
    reg.forget("a1");
    assert!(reg.of("a1").is_empty());
}

#[test]
fn a_program_cannot_declare_a_reserved_or_repeated_or_malformed_verb() {
    let reg = DynRegistry::new();
    let reserved: &[&[Verb]] = &[&[Verb::of::<Wire>(
        "wire",
        &fantastic_kernel::test_support::NO_TEXTS,
    )]];
    for (decl, why) in [
        (json!([{"name":"wire","inputSchema":{}}]), "already a verb"),
        (
            json!([{"name":"x","inputSchema":{}},{"name":"x","inputSchema":{}}]),
            "already a verb",
        ),
        (
            json!([{"description":"no name","inputSchema":{}}]),
            "missing field `name`",
        ),
        (json!([{"name":"","inputSchema":{}}]), "empty or already"),
        (json!([{"name":"x"}]), "missing field `inputSchema`"),
        (json!([{"name":"x","inputSchema":5}]), "invalid type"),
        (json!({"name":"x"}), "invalid type"),
    ] {
        let r = reg.declare("a1", &decl, reserved).unwrap_err();
        assert!(r["error"].as_str().unwrap().contains(why), "{decl}: {r}");
    }
    // a refused declaration leaves the agent's list as it was
    assert!(reg.of("a1").is_empty());
}

fn either() -> Value {
    json!({
        "type": "object",
        "description": "Remove entries.",
        "properties": {
            "before_id": {"type": "string", "description": "Cut point."},
            "ids": {"type": "array", "items": {"type": "string"}, "minItems": 1}
        },
        "anyOf": [{"required": ["before_id"]}, {"required": ["ids"]}],
        "additionalProperties": false
    })
}

#[test]
fn any_of_requires_one_alternative_and_names_them_in_the_refusal() {
    let s = either();
    assert!(validate("cut", &s, &json!({"type":"cut","before_id":"a"})).is_ok());
    assert!(validate("cut", &s, &json!({"type":"cut","ids":["a"]})).is_ok());
    assert!(validate(
        "cut",
        &s,
        &json!({"type":"cut","before_id":"a","ids":["b"]})
    )
    .is_ok());
    let r = validate("cut", &s, &json!({"type":"cut"})).expect_err("refused");
    let text = r.to_string();
    assert!(
        text.contains("one of before_id | ids is required"),
        "{text}"
    );
    assert!(
        text.contains("missing_arg") || text.contains("MISSING"),
        "{text}"
    );
    // an empty list is a wrong value, refused by the list's own bound
    assert!(validate("cut", &s, &json!({"type":"cut","ids":[]})).is_err());
}

#[test]
fn one_of_refuses_none_and_more_than_one() {
    let mut s = either();
    let o = s.as_object_mut().unwrap();
    let alts = o.remove("anyOf").unwrap();
    o.insert("oneOf".to_string(), alts);
    assert!(validate("cut", &s, &json!({"type":"cut","ids":["a"]})).is_ok());
    let none = validate("cut", &s, &json!({"type":"cut"})).expect_err("refused");
    assert!(none
        .to_string()
        .contains("one of before_id | ids is required"));
    let both = validate(
        "cut",
        &s,
        &json!({"type":"cut","before_id":"a","ids":["b"]}),
    )
    .expect_err("refused");
    assert!(
        both.to_string()
            .contains("only one of before_id | ids may be given"),
        "{both}"
    );
}

#[test]
fn alternatives_may_be_groups_of_fields() {
    let s = json!({
        "type": "object",
        "properties": {"a": {"type":"string"}, "b": {"type":"string"}, "c": {"type":"string"}},
        "anyOf": [{"required": ["a", "b"]}, {"required": ["c"]}]
    });
    assert!(validate("v", &s, &json!({"a":"1","b":"2"})).is_ok());
    assert!(validate("v", &s, &json!({"c":"1"})).is_ok());
    let r = validate("v", &s, &json!({"a":"1"})).expect_err("refused");
    assert!(
        r.to_string().contains("one of (a + b) | c is required"),
        "{r}"
    );
}

#[test]
fn reflect_and_docs_render_the_alternatives() {
    let s = either();
    let row = Row {
        name: "cut",
        schema: &s,
    };
    let line = verbs::line(&row);
    assert!(
        line.contains("one of before_id | ids is required"),
        "{line}"
    );
    let d = verbs::detail(&row);
    assert!(d.contains("one of before_id | ids is required."), "{d}");
    assert!(!line.contains("any|any"), "{line}");
}

fn versions() -> Value {
    json!({"type": "object", "required": ["versions"], "properties": {
    "versions": {"type": "array", "items": {"type": "object",
        "required": ["branch"], "additionalProperties": false,
        "properties": {
            "branch": {"type": "string", "minLength": 1},
            "tags": {"type": "array", "items": {"type": "string", "pattern": "^[a-z]+$"}}
        }}}}})
}

fn refused_at(payload: Value) -> (String, String) {
    let r = validate("v", &versions(), &payload).unwrap_err();
    (
        r["arg"].as_str().unwrap().to_string(),
        r["reason"].as_str().unwrap_or_default().to_string(),
    )
}

#[test]
fn array_items_are_checked_by_their_fields_and_the_refusal_names_the_path() {
    assert!(validate("v", &versions(), &json!({"versions": [{"branch": "main"}]})).is_ok());
    // empty text
    assert_eq!(
        refused_at(json!({"versions": [{"branch": "main"}, {"branch": ""}]})).0,
        "versions[1].branch"
    );
    // missing required field
    let r = validate("v", &versions(), &json!({"versions": [{}]})).unwrap_err();
    assert_eq!(r["arg"], "versions[0].branch");
    assert_eq!(r["reason"], "missing_arg");
    // wrong type
    assert_eq!(
        refused_at(json!({"versions": [{"branch": 3}]})).0,
        "versions[0].branch"
    );
    // unknown field
    assert_eq!(
        refused_at(json!({"versions": [{"branch": "a", "x": 1}]})).0,
        "versions[0].x"
    );
    // an item that is not an object
    assert_eq!(refused_at(json!({"versions": ["a"]})).0, "versions[0]");
    // a pattern inside a list inside an item
    assert_eq!(
        refused_at(json!({"versions": [{"branch": "a", "tags": ["ok", "NO"]}]})).0,
        "versions[0].tags[1]"
    );
}

fn nullable() -> Value {
    json!({"type": "object", "required": ["max", "name"], "properties": {
        "max": {"type": ["integer", "null"]},
        "name": {"type": "string"},
        "note": {"type": ["string", "null"]}
    }})
}

#[test]
fn required_nullable_takes_null_and_is_refused_when_absent() {
    let ok = validate("v", &nullable(), &json!({"max": null, "name": "a"})).unwrap();
    assert!(ok["max"].is_null());
    let r = validate("v", &nullable(), &json!({"name": "a"})).unwrap_err();
    assert_eq!(
        (r["reason"].as_str(), r["arg"].as_str()),
        (Some("missing_arg"), Some("max"))
    );
    // a nullable that is not required may be absent or null
    assert!(validate(
        "v",
        &nullable(),
        &json!({"max": 1, "name": "a", "note": null})
    )
    .is_ok());
    assert!(validate("v", &nullable(), &json!({"max": 1, "name": "a"})).is_ok());
}

#[test]
fn null_is_refused_where_the_type_does_not_include_null() {
    let r = validate("v", &nullable(), &json!({"max": 1, "name": null})).unwrap_err();
    assert_eq!(
        (r["reason"].as_str(), r["arg"].as_str()),
        (Some("bad_arg"), Some("name"))
    );
    let r = validate("v", &versions(), &json!({"versions": null})).unwrap_err();
    assert_eq!(r["arg"], "versions");
}

// ─── a call given as text (#1313) ────────────────────────────────────────────

/// A verb with one argument of every shape a declaration has.
fn every_shape() -> Value {
    json!({"type": "object", "additionalProperties": false, "required": ["path"],
    "properties": {
        "path": {"type": "string"},
        "limit": {"type": ["integer", "null"], "minimum": 1, "maximum": 500},
        "style": {"type": "string", "enum": ["calm", "loud"]},
        "edits": {"type": "array", "items": {"type": "object", "additionalProperties": false,
            "required": ["file"],
            "properties": {"file": {"type": "string"}, "hunks": {"type": ["integer", "null"]}}}},
        "prices": {"type": "object", "additionalProperties": {"type": "object",
            "properties": {"input": {"type": "number"}}}},
        "line": {"oneOf": [
            {"type": "object", "required": ["call"], "additionalProperties": false,
             "properties": {"call": {"type": "array", "items": {"type": "string"}}}},
            {"type": "object", "required": ["call", "times"], "additionalProperties": false,
             "properties": {"call": {"type": "array", "items": {"type": "string"}},
                            "times": {"type": "integer"}}}
        ]},
        "key": {"type": "string", "minLength": 9, "writeOnly": true},
        "dry_run": {"type": "boolean", "default": false}
    }})
}

#[test]
fn a_call_given_as_text_is_the_typed_call() {
    let text = json!({"type": "v", "path": "007", "limit": "20", "style": " calm\n",
        "edits": [{"file": "a", "hunks": "1"}, {"file": "b"}],
        "prices": {"m.1": {"input": "1.5"}},
        "line": {"call": ["send"], "times": "3"}});
    let typed = json!({"path": "007", "limit": 20, "style": "calm",
        "edits": [{"file": "a", "hunks": 1}, {"file": "b"}],
        "prices": {"m.1": {"input": 1.5}},
        "line": {"call": ["send"], "times": 3}, "dry_run": false});
    assert_eq!(validate("v", &every_shape(), &text).unwrap(), typed);
}

#[test]
fn every_fault_is_told_in_one_reply_by_its_full_path() {
    let r = validate(
        "v",
        &every_shape(),
        &json!({"limit": "many", "style": "soft",
                "edits": [{"file": "a", "hunks": "two"}, {"hunks": "2", "x": "1"}],
                "prices": {"m.1": {"input": "1,5"}},
                "line": {"call": "send", "times": "3"},
                "dryrun": "true"}),
    )
    .unwrap_err();
    assert_eq!(
        r["error"].as_str().unwrap().lines().collect::<Vec<_>>(),
        [
            "v: argument 'limit' must be int >= 1 <= 500 or null, got text \"many\"",
            "v: argument 'style' must be 'calm'|'loud', got text \"soft\"",
            "v: argument 'edits[0].hunks' must be int or null, got text \"two\"",
            "v: unknown argument 'edits[1].x'",
            "v: missing argument 'edits[1].file'",
            "v: argument 'prices.m.1.input' must be number, got text \"1,5\"",
            "v: argument 'line.call' must be list[string], got text \"send\"",
            "v: unknown argument 'dryrun'",
            "v: missing argument 'path'",
        ]
    );
    assert_eq!(r["arg"], "limit", "the first one");
    assert_eq!(r["reason"], "bad_arg");
    assert_eq!(r["verb"], "v");
    assert!(
        r["hint"]
            .as_str()
            .unwrap()
            .starts_with("v takes — args: path:string (req), "),
        "{r}"
    );
}

#[test]
fn a_limit_is_judged_on_the_value_read() {
    for (text, fits) in [("0", false), ("1", true), ("500", true), ("9999", false)] {
        let r = validate("v", &every_shape(), &json!({"path": "a", "limit": text}));
        assert_eq!(r.is_ok(), fits, "{text}: {r:?}");
    }
    let r = validate("v", &every_shape(), &json!({"path": "a", "limit": "0"})).unwrap_err();
    assert_eq!(
        r["error"],
        "v: argument 'limit' must be int >= 1 <= 500 or null, got int"
    );
}

#[test]
fn what_was_given_is_repeated_short_on_one_line_and_never_a_secret() {
    let long = format!("a\nb{}", "é".repeat(80));
    let r = validate("v", &every_shape(), &json!({"path": "a", "limit": long})).unwrap_err();
    let shown = format!("got text \"a\\nb{}…\"", "é".repeat(57));
    assert!(r["error"].as_str().unwrap().ends_with(&shown), "{r}");
    let r = validate("v", &every_shape(), &json!({"path": "a", "key": "s3cr3t"})).unwrap_err();
    assert_eq!(
        r["error"],
        "v: argument 'key' must be string of at least 9 character(s), got str"
    );
}

#[test]
fn a_call_with_nothing_to_read_is_not_copied() {
    let schema = json!({"type": "object", "properties": {
        "limit": {"type": "integer"}, "ids": {"type": "array", "items": {"type": "string"}}}});
    let typed = json!({"type": "v", "limit": 5, "ids": ["1"]});
    assert!(matches!(
        verbs::check("v", &schema, &typed).unwrap(),
        verbs::Args::Borrowed(_)
    ));
    let text = json!({"type": "v", "limit": "5", "ids": ["1"]});
    assert!(matches!(
        verbs::check("v", &schema, &text).unwrap(),
        verbs::Args::Owned(_)
    ));
}

/// A number that need not be whole is held to every limit declared on it, the open ones
/// included, given as a number or as text.
#[test]
fn a_number_is_held_to_its_open_and_closed_limits() {
    let schema = json!({"type": "object", "additionalProperties": false, "properties": {
        "share": {"type": "number", "minimum": 0, "exclusiveMaximum": 1},
        "secs": {"type": "number", "exclusiveMinimum": 0, "maximum": 2.5},
    }});
    let takes = |arg: &str, v: Value| validate("v", &schema, &json!({ arg: v })).is_ok();
    for (arg, ok, not) in [
        (
            "share",
            [json!(0), json!(0.999), json!("0.5")],
            [json!(-0.001), json!(1), json!("1.0")],
        ),
        (
            "secs",
            [json!(0.001), json!(2.5), json!("2")],
            [json!(0), json!(2.6), json!("0")],
        ),
    ] {
        for v in ok {
            assert!(takes(arg, v.clone()), "{arg}: {v}");
        }
        for v in not {
            assert!(!takes(arg, v.clone()), "{arg}: {v}");
        }
        assert!(!takes(arg, json!(true)), "{arg}: a flag is no number");
        assert!(!takes(arg, json!(null)), "{arg}: null is no number");
    }
}

/// Under `oneOf` an object that two shapes take is refused: which one was meant is not
/// for the engine to guess. Under `anyOf` it is taken.
#[test]
fn an_object_that_fits_two_shapes_is_refused_where_exactly_one_is_taken() {
    let shapes = json!([
        {"type": "object", "additionalProperties": false, "properties": {"a": {"type": "integer"}}},
        {"type": "object", "additionalProperties": false,
         "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}}},
    ]);
    let schema = |key: &str| json!({"type": "object", "properties": {"how": {key: shapes}}});
    let r = validate("v", &schema("oneOf"), &json!({"how": {"a": 1}})).unwrap_err();
    assert_eq!(r["reason"], "bad_arg");
    assert_eq!(r["arg"], "how");
    assert_eq!(
        r["error"],
        "v: argument 'how' must match exactly one shape, got dict"
    );
    assert!(validate("v", &schema("oneOf"), &json!({"how": {"a": 1, "b": 2}})).is_ok());
    assert!(validate("v", &schema("anyOf"), &json!({"how": {"a": 1}})).is_ok());
}
