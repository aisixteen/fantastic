//! The rows of a MEMORY STORE, apart from any store: the verbs every memory store
//! answers ([`verbs`]) and the checks every store runs on what it is given (an
//! `append`'s rows, an `inject`'s tables, a `copy`'s rights). The in-RAM store
//! (`ram_store`) and the durable one (`sqlite_store`) both build on this crate, so a
//! caller cannot tell the two apart. A library, not a bundle: it registers nothing.

#![deny(missing_docs)]

use std::collections::HashSet;

use fantastic_kernel::refusal::{refusal, with, BAD_ARG, EXISTS};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

pub mod verbs;

#[cfg(test)]
mod tests;

/// This crate's refusal texts, by key (#760): code names the key, the file holds the text.
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// One stored row (without `refs` — those live in `fold_refs`).
/// One stored row.
pub type Row = Map<String, Value>;

/// A row id inside a stored row or a dump: a positive JSON integer.
pub fn as_id(x: &Value) -> Option<i64> {
    match x {
        Value::Number(n) => n.as_i64().filter(|i| *i > 0),
        _ => None,
    }
}

/// The `refs` list of a staged row, when it has one ([`stage_rows`] checked it).
pub fn row_refs(row: &Map<String, Value>) -> Option<&Vec<Value>> {
    row.get("refs")
        .filter(|v| !v.is_null())
        .and_then(Value::as_array)
}

/// The refs of the images `row` names (`images: [{ref, …}]`): the bytes `put_bytes` keeps
/// beside the rows.
pub fn image_refs(row: &Map<String, Value>) -> impl Iterator<Item = &str> {
    row.get("images")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|image| image.get("ref").and_then(Value::as_str))
}

/// Is this `prune` of every row its caller has (every id, nothing kept)? Then the
/// caller's bytes go with its rows: a deleted agent leaves nothing behind.
pub fn prunes_everything(a: &verbs::Prune) -> bool {
    a.before_id == Some(i64::MAX) && a.keep.as_ref().is_none_or(Vec::is_empty)
}

/// The rows of an `append` as maps — shared by every store that answers the verb:
/// each row gets the id it carries or one minted, no id twice in the batch. The
/// engine already checked the types of `id` and `refs`; a store still checks
/// whether the rows and the refs exist for its owner.
pub fn stage_rows(
    rows: &[verbs::AppendRow],
    mut mint: impl FnMut() -> i64,
) -> Result<Vec<Map<String, Value>>, Value> {
    let mut staged: Vec<Map<String, Value>> = Vec::new();
    let mut batch: HashSet<i64> = HashSet::new();
    for r in rows {
        let rid =
            r.id.map_or_else(&mut mint, |n| i64::try_from(n.get()).unwrap_or(i64::MAX));
        if !batch.insert(rid) {
            let mut e = refusal(
                EXISTS,
                REFUSALS.render("append_exists", &[("rid", &rid.to_string())]),
            );
            with(&mut e, "id", json!(rid));
            return Err(e);
        }
        let mut row = r.rest.clone();
        row.insert("id".to_string(), Value::from(rid));
        if let Some(refs) = &r.refs {
            row.insert("refs".to_string(), json!(refs));
        }
        staged.push(row);
    }
    Ok(staged)
}

fn bad_tables(msg: &str) -> Value {
    let mut r = refusal(BAD_ARG, msg);
    with(&mut r, "arg", json!("tables"));
    r
}

/// A validated `dump`, ready to write — every key and FK checked; a refusal on the
/// first violation (nothing half-loaded). The ONE check `inject` runs in every
/// memory store (this one and the durable one).
pub struct Staged {
    /// The rows, by owner.
    pub rows: Vec<(String, Vec<Row>)>,
    /// The folds: owner, fold id, member ids.
    pub fold_refs: Vec<(String, i64, Vec<i64>)>,
}

/// Check a `dump` and stage it.
///
/// # Errors
/// The refusal for the first row or fold that breaks a key or foreign key.
pub fn stage_tables(tables: &verbs::StoreTables) -> Result<Staged, Value> {
    let mut by_owner: Vec<(String, Vec<Row>)> = Vec::new();
    for item in tables.rows.iter().flatten() {
        let owner = item.get("owner").and_then(Value::as_str);
        let (Some(_), Some(owner)) = (item.as_object(), owner) else {
            return Err(bad_tables(&REFUSALS.render("inject_needs_owner_row", &[])));
        };
        let row = item.get("row").and_then(Value::as_object);
        let Some(id) = row.and_then(|r| r.get("id")).and_then(as_id) else {
            return Err(bad_tables(REFUSALS.text("inject_needs_id")));
        };
        let mut r: Row = row
            .expect("checked")
            .iter()
            .filter(|(k, _)| k.as_str() != "refs")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        r.insert("id".to_string(), Value::from(id));
        match by_owner.iter_mut().find(|(o, _)| o == owner) {
            Some((_, v)) => v.push(r),
            None => by_owner.push((owner.to_string(), vec![r])),
        }
    }
    let mut have: HashSet<(String, i64)> = HashSet::new();
    for (owner, rs) in &by_owner {
        let mut seen: HashSet<i64> = HashSet::new();
        for r in rs {
            let id = r.get("id").and_then(Value::as_i64).unwrap_or(0);
            if !seen.insert(id) {
                let mut e = refusal(
                    EXISTS,
                    REFUSALS.render(
                        "inject_duplicate",
                        &[("owner", owner), ("id", &id.to_string())],
                    ),
                );
                with(&mut e, "id", json!(id));
                return Err(e);
            }
            have.insert((owner.clone(), id));
        }
    }
    let has = |owner: &str, id: i64| have.contains(&(owner.to_string(), id));
    let mut fold_refs = Vec::new();
    for fr in tables.fold_refs.iter().flatten() {
        let owner = fr
            .get("owner")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let fold = fr.get("fold").and_then(as_id);
        let members: Vec<Value> = fr
            .get("members")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(fold) = fold.filter(|f| has(&owner, *f)) else {
            return Err(bad_tables(&REFUSALS.render(
                "inject_fold_no_row",
                &[(
                    "fold",
                    &fold.map_or_else(|| "None".to_string(), |f| f.to_string()),
                )],
            )));
        };
        if !members.iter().all(|m| has(&owner, as_id(m).unwrap_or(-1))) {
            return Err(bad_tables(&REFUSALS.render(
                "inject_fold_missing_member",
                &[("fold", &fold.to_string())],
            )));
        }
        fold_refs.push((owner, fold, members.iter().filter_map(as_id).collect()));
    }
    Ok(Staged {
        rows: by_owner,
        fold_refs,
    })
}

/// The kernel's word on a `copy`, asked as the caller: `from` is in its own tree
/// (a line on `from`, any verb, is never a read of its rows) and it holds create
/// or update over `to`. The kernel knows
/// agents and levels only; the rows are this store's. Each refusal is the unknown
/// answer for the id it is about, byte-identical to a missing id. Shared with
/// every store that answers `copy`.
///
/// # Errors
/// The unknown answer for `from` or `to`.
pub fn may_copy(kernel: &Kernel, a: &verbs::CopyRows) -> Result<(), Value> {
    use fantastic_kernel::Held;
    let (from, to) = (AgentId::from(a.from.as_str()), AgentId::from(a.to.as_str()));
    // no origin scope is nobody, never the operator
    let Some(asker) = fantastic_kernel::send::origin_scope() else {
        return Err(fantastic_kernel::unknown_agent(from.as_str()));
    };
    if !kernel.holds(asker.as_ref(), Held::Own, &from) {
        return Err(kernel.unknown_to(asker.as_ref(), from.as_str()));
    }
    if !kernel.holds(asker.as_ref(), Held::Update, &to) {
        return Err(kernel.unknown_to(asker.as_ref(), to.as_str()));
    }
    Ok(())
}

/// A WRITE BY A DELETED OWNER IS REFUSED (#1266): rows, bytes or a copy landing under
/// `owner` after `owner` was deleted in this process
/// ([`fantastic_kernel::lifecycle::deleted`]). A deleted agent's pass may still be
/// running, and a write it sent before the delete may reach the store after the
/// purge. The answer is the unknown one, byte-identical to a missing id. Asked under
/// the store's own lock, in the same hold as the write, so the purge cannot land
/// between the check and the write. Shared with every memory store.
///
/// # Errors
/// The unknown answer for `owner`.
pub fn may_write(kernel: &Kernel, owner: &str) -> Result<(), Value> {
    if fantastic_kernel::lifecycle::deleted(kernel, &AgentId::from(owner)) {
        return Err(fantastic_kernel::unknown_agent(owner));
    }
    Ok(())
}
