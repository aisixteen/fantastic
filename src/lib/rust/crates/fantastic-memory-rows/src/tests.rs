//! The checks' refusals read their texts from `res/refusals.txt` (#760), word for word
//! what the code built before.

use super::*;

fn tables(v: Value) -> verbs::StoreTables {
    serde_json::from_value(v).expect("store tables")
}

fn error_of(r: &Value) -> &str {
    r["error"].as_str().expect("an error text")
}

#[test]
fn an_append_with_one_id_twice_is_refused_with_its_text() {
    let rows: Vec<verbs::AppendRow> =
        serde_json::from_value(json!([{"id": 7, "role": "user"}, {"id": 7, "role": "user"}]))
            .expect("append rows");
    let e = stage_rows(&rows, || 1).expect_err("a repeated id");
    assert_eq!(error_of(&e), "append: row 7 already exists for this owner");
    assert_eq!(e["id"], json!(7));
}

#[test]
fn the_inject_refusals_read_as_before() {
    let cases = [
        (
            json!({"rows": [{"row": {"id": 1}}]}),
            "inject: every row needs its `owner` and its `row`",
        ),
        (
            json!({"rows": [{"owner": "a", "row": {"id": "x"}}]}),
            "inject: every row needs an int id",
        ),
        (
            json!({"rows": [{"owner": "a", "row": {"id": 1}}, {"owner": "a", "row": {"id": 1}}]}),
            "inject: duplicate row (a, 1)",
        ),
        (
            json!({"rows": [{"owner": "a", "row": {"id": 1}}],
                   "fold_refs": [{"owner": "a", "fold": 9, "members": [1]}]}),
            "inject: fold_refs names no row 9",
        ),
        (
            json!({"rows": [{"owner": "a", "row": {"id": 1}}],
                   "fold_refs": [{"owner": "a", "members": [1]}]}),
            "inject: fold_refs names no row None",
        ),
        (
            json!({"rows": [{"owner": "a", "row": {"id": 1}}],
                   "fold_refs": [{"owner": "a", "fold": 1, "members": [2]}]}),
            "inject: fold 1 refs a missing row",
        ),
    ];
    for (input, want) in cases {
        let Err(e) = stage_tables(&tables(input.clone())) else {
            panic!("{input} was staged");
        };
        assert_eq!(error_of(&e), want, "{input}");
    }
}

#[test]
fn every_refusal_text_is_named_by_the_code() {
    let src = include_str!("lib.rs");
    for key in REFUSALS.keys() {
        assert!(src.contains(&format!("\"{key}\"")), "{key} is never used");
    }
}
