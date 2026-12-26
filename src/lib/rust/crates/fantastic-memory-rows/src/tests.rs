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

fn append_rows(v: Value) -> Vec<verbs::AppendRow> {
    serde_json::from_value(v).expect("append rows")
}

fn row(v: Value) -> Row {
    v.as_object().cloned().expect("a row")
}

/// A row id is a positive JSON integer: a store never takes a zero, a negative, a
/// fraction, a text or a number past an `i64` for one.
#[test]
fn only_a_positive_integer_is_a_row_id() {
    assert_eq!(as_id(&json!(1)), Some(1));
    assert_eq!(as_id(&json!(i64::MAX)), Some(i64::MAX));
    for no in [
        json!(0),
        json!(-3),
        json!(1.5),
        json!(u64::MAX),
        json!("7"),
        json!(null),
        json!(true),
        json!([1]),
    ] {
        assert_eq!(as_id(&no), None, "{no}");
    }
}

/// An `append` keeps the id a row carries and mints the others in the batch's order;
/// the row's own fields stay, and its `refs` ride on the staged row for the store's
/// own check.
#[test]
fn an_append_keeps_a_given_id_and_mints_the_others() {
    let rows = append_rows(json!([
        {"role": "user", "content": "a"},
        {"id": 40, "role": "assistant"},
        {"kind": "fold", "refs": [40, 41]},
    ]));
    let mut next = 40;
    let staged = stage_rows(&rows, || {
        next += 1;
        next
    })
    .expect("staged");
    let ids: Vec<&Value> = staged.iter().map(|r| &r["id"]).collect();
    assert_eq!(ids, [&json!(41), &json!(40), &json!(42)]);
    assert_eq!(
        Value::Object(staged[0].clone()),
        json!({"id": 41, "role": "user", "content": "a"})
    );
    assert_eq!(row_refs(&staged[0]), None, "a row with no refs has none");
    assert_eq!(row_refs(&staged[2]), Some(&vec![json!(40), json!(41)]));
}

/// No id twice in a batch, a minted one included: the id the kernel hands out next is
/// refused when a row of the same batch already carries it.
#[test]
fn a_minted_id_a_row_of_the_batch_carries_is_refused() {
    let rows = append_rows(json!([{"id": 5, "role": "user"}, {"role": "assistant"}]));
    let e = stage_rows(&rows, || 5).expect_err("the minted id is taken");
    assert_eq!(e["reason"], json!(EXISTS));
    assert_eq!(e["id"], json!(5));
    assert_eq!(error_of(&e), "append: row 5 already exists for this owner");
}

/// `refs` that are null or no list are no refs: a store checks only a real list.
#[test]
fn only_a_list_is_a_rows_refs() {
    assert_eq!(row_refs(&row(json!({"id": 1, "refs": null}))), None);
    assert_eq!(row_refs(&row(json!({"id": 1, "refs": "2"}))), None);
    assert_eq!(row_refs(&row(json!({"id": 1, "refs": []}))), Some(&vec![]));
}

/// The bytes a row names are its images' `ref`s: an image with no `ref`, or one that
/// is no text, names none, and a row without images names none.
#[test]
fn a_rows_images_name_the_bytes_kept_beside_it() {
    let with = row(json!({"images": [
        {"ref": "a.png", "media_type": "image/png"},
        {"media_type": "image/png"},
        {"ref": 5},
        {"ref": "b.jpg"},
    ]}));
    assert_eq!(image_refs(&with).collect::<Vec<_>>(), ["a.png", "b.jpg"]);
    assert_eq!(image_refs(&row(json!({"content": "x"}))).count(), 0);
    assert_eq!(image_refs(&row(json!({"images": "a.png"}))).count(), 0);
}

/// A `prune` takes the caller's bytes with it only when it is "every row below an id"
/// with nothing kept: a `keep` list or exact `ids` leave rows, so the bytes stay.
#[test]
fn only_a_prune_of_all_below_an_id_with_nothing_kept_empties_the_owner() {
    let prune = |v: Value| serde_json::from_value::<verbs::Prune>(v).expect("a prune");
    assert!(prunes_all_below(&prune(json!({"before_id": 9}))));
    assert!(prunes_all_below(&prune(
        json!({"before_id": 9, "keep": []})
    )));
    assert!(!prunes_all_below(&prune(
        json!({"before_id": 9, "keep": ["mark"]})
    )));
    assert!(!prunes_all_below(&prune(json!({"ids": [1, 2]}))));
}

/// A `dump` is staged by owner in the order given: the same id under two owners is two
/// rows, a row's own `refs` key is dropped (the folds are the `fold_refs` table), and
/// each fold names its owner, its row and its members.
#[test]
fn a_dump_is_staged_by_owner_with_its_folds() {
    let Ok(staged) = stage_tables(&tables(json!({
        "rows": [
            {"owner": "a", "row": {"id": 1, "role": "user"}},
            {"owner": "b", "row": {"id": 1, "role": "user"}},
            {"owner": "a", "row": {"id": 2, "kind": "fold", "refs": [1]}},
        ],
        "fold_refs": [{"owner": "a", "fold": 2, "members": [1]}],
    }))) else {
        panic!("a sound dump was refused");
    };
    let rows: Vec<(String, Vec<Value>)> = staged
        .rows
        .into_iter()
        .map(|(o, rs)| (o, rs.into_iter().map(Value::Object).collect()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "a".to_string(),
                vec![
                    json!({"id": 1, "role": "user"}),
                    json!({"id": 2, "kind": "fold"})
                ]
            ),
            ("b".to_string(), vec![json!({"id": 1, "role": "user"})]),
        ]
    );
    assert_eq!(staged.fold_refs, [("a".to_string(), 2, vec![1])]);
    // an empty dump is a sound one: it empties the store
    let Ok(empty) = stage_tables(&tables(json!({}))) else {
        panic!("an empty dump was refused");
    };
    assert!(empty.rows.is_empty() && empty.fold_refs.is_empty());
}

/// A fold reaches only its own owner's rows: a member or a fold row that another owner
/// holds is a missing one, and the refusal names the `tables` argument.
#[test]
fn a_fold_never_reaches_another_owners_rows() {
    let rows = json!([
        {"owner": "a", "row": {"id": 1}},
        {"owner": "a", "row": {"id": 2}},
        {"owner": "b", "row": {"id": 3}},
    ]);
    for (fold, want) in [
        (
            json!({"owner": "a", "fold": 2, "members": [1, 3]}),
            "inject: fold 2 refs a missing row",
        ),
        (
            json!({"owner": "b", "fold": 2, "members": [3]}),
            "inject: fold_refs names no row 2",
        ),
        (
            json!({"fold": 2, "members": [1]}),
            "inject: fold_refs names no row 2",
        ),
    ] {
        let input = json!({"rows": rows, "fold_refs": [fold]});
        let Err(e) = stage_tables(&tables(input.clone())) else {
            panic!("{input} was staged");
        };
        assert_eq!(error_of(&e), want, "{input}");
        assert_eq!(e["reason"], json!(BAD_ARG), "{input}");
        assert_eq!(e["arg"], json!("tables"), "{input}");
    }
}
