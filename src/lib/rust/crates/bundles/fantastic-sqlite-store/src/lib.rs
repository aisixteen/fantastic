//! sqlite_store — the DURABLE memory store agent (`sqlite_store.tools`).
//!
//! A mirror of the lib's `ram_store` (
//! `fantastic-ram-store`) — except `query` / `query_allow`, which belong to
//! `sqlite_store` only: the SAME verbs, arguments, replies, refusal reasons and
//! reflect, over the SAME tables with the same keys, uniqueness and foreign-key
//! cascades — kept in ONE SQLite file per store agent instead of RAM maps. A caller
//! cannot tell the two apart, except that this one survives the process.
//!
//! ```text
//!   rows       PRIMARY KEY (owner, id)             the row dict, minus `refs` (JSON)
//!   ref_lists  PRIMARY KEY (owner, fold)           "this row carries a refs list"
//!              FK (owner, fold)   → rows ON DELETE CASCADE
//!   fold_refs  PRIMARY KEY (owner, fold, pos)      a fold's members, in order
//!              FK (owner, fold)   → ref_lists ON DELETE CASCADE
//!              FK (owner, member) → rows      ON DELETE CASCADE
//!   text_ids   PRIMARY KEY (owner, id), rowid          a row's number in the index
//!   text_idx   FTS5 (trigram, contentless) over the lowercased text — the search
//!              index; it keeps the trigrams only, never a second copy of the text
//! ```
//!
//! OWNER = CALLER: every row is keyed by who wrote it, `<kernel guid>|<agent id>`
//! (`<kernel guid>|kernel` for the operator and the kernel's own bookkeeping); a
//! caller reads and writes its own rows. Who may call any verb — `inject` /
//! `dump` included — is the kernel's call gate alone.
//!
//! `ref_lists` exists because ram_store keeps a fold's refs list even after every
//! member was pruned (`refs: []`); a bare member table could not say "empty list"
//! apart from "no list".
//!
//! SEARCH keeps ram_store's semantics exactly — a case-insensitive SUBSTRING, then
//! line by line — with the trigram index doing the candidate filter (`MATCH`), so a
//! query of any length gives the same answer and one of three chars or more is
//! answered by the index.
//!
//! ONE WRITER, MANY READERS (#1356); every verb is one transaction. A write runs on the
//! store's one writing connection, under its lock: tables raced under concurrent agents and
//! the flusher crash the kernel. A read (`read`, `search`, `dump`, `get_bytes`, the counts of
//! `reflect`) runs on a read-only connection of its own: it waits for no one and no one waits
//! for it. It sees every row saved before it began, and stops when its caller is gone.
//!
//! The file: `path` on the record, REQUIRED (no default), relative to the directory
//! the kernel runs in, never absolute and never climbing out (`..`).
//! `synchronous` (`normal`, the default, or `full`; never off) sets the file's SQLite `synchronous` pragma; the file is WAL either way.

#![deny(missing_docs)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_bundle::{py_json_dumps, py_repr_value, py_splitlines, py_strip};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::outcome::{body_at, Blob};
use fantastic_kernel::refusal::{
    missing, refusal, refusal_hint, with, BAD_ARG, EXISTS, NOT_ALLOWED, NOT_FOUND, UNHANDLED,
};
use fantastic_kernel::{AgentId, Kernel};
use fantastic_memory_rows::{
    as_id, image_refs, may_copy, may_write, prunes_all_below, row_refs, stage_rows, stage_tables,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "sqlite_store.tools";

pub mod record;
pub mod verbs;

const OPERATOR: &str = "kernel";

/// The rows `query` returns when `limit` is absent, and the most it ever returns.
const QUERY_LIMIT_DEFAULT: u64 = 500;
const QUERY_LIMIT_MAX: u64 = 5000;

/// The store's renderer (an ES module, `export function mount(ctx)`): the allowlist as
/// (file, size) rows, from the store's `reflect` (`ctx.reflect`, read again with
/// `ctx.agent.reflect`); it re-reads on the store's published writes (`ctx.agent.on`).
const RENDERER: &str = include_str!("store_renderer.js");

/// The store's ratatui view (`store_ratatui.json`): rows, folds and a search over the caller's own rows.
const RATATUI: &str = include_str!("store_ratatui.json");

type Row = Map<String, Value>;

/// ram_store `_text_of`: the content as text, a title prefixed on its own line.
fn text_of(row: &Row) -> String {
    let text = match row.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => py_json_dumps(other, false, None),
        None => "null".to_string(),
    };
    match row.get("title") {
        Some(Value::String(t)) if !t.is_empty() => format!("{t}\n{text}"),
        _ => text,
    }
}

/// The search index again from every stored row (once, for a database made before the index went contentless).
/// The caller holds the transaction.
fn reindex(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(STORE_TEXTS.text("reindex_clear"))?;
    let all: Vec<(String, i64, String)> = {
        let mut st = c.prepare(STORE_TEXTS.text("reindex_rows"))?;
        let found = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        found
    };
    let db = Db(c);
    for (owner, rid, text) in all {
        db.index(&owner, rid, &text_of(&doc(&text)))?;
    }
    Ok(())
}

fn db_err(e: rusqlite::Error) -> Value {
    refusal(
        UNHANDLED,
        REFUSALS.render("db_error", &[("e", &e.to_string())]),
    )
}

/// A file-system failure `e` at the folder `path`, as the store says it.
fn path_io(path: &Path, e: &std::io::Error) -> String {
    REFUSALS.render(
        "path_io",
        &[("path", &path.display().to_string()), ("e", &e.to_string())],
    )
}

fn doc(text: &str) -> Row {
    #[cfg(test)]
    tests::DOCS_PARSED.with(|c| c.set(c.get() + 1));
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn to_text(v: &Row) -> String {
    serde_json::to_string(&Value::Object(v.clone())).expect("a row serialises")
}

// ─── the tables, over one connection (the writer's, under its lock, or a reader's own) ─────

struct Db<'a>(&'a Connection);

impl Db<'_> {
    fn has(&self, owner: &str, rid: i64) -> rusqlite::Result<bool> {
        self.0
            .query_row(
                "SELECT 1 FROM rows WHERE owner = ?1 AND id = ?2",
                params![owner, rid],
                |_| Ok(()),
            )
            .optional()
            .map(|o| o.is_some())
    }

    /// Has the owner any row?
    fn any(&self, owner: &str) -> rusqlite::Result<bool> {
        self.0.query_row(
            "SELECT EXISTS (SELECT 1 FROM rows WHERE owner = ?1)",
            params![owner],
            |r| r.get(0),
        )
    }

    /// The owner's ids, ascending (ram_store keeps `order` sorted by id).
    fn ids(&self, owner: &str) -> rusqlite::Result<Vec<i64>> {
        let mut st = self
            .0
            .prepare_cached("SELECT id FROM rows WHERE owner = ?1 ORDER BY id")?;
        let out = st
            .query_map(params![owner], |r| r.get::<_, i64>(0))?
            .collect();
        out
    }

    fn row(&self, owner: &str, rid: i64) -> rusqlite::Result<Option<Row>> {
        self.0
            .query_row(
                "SELECT doc FROM rows WHERE owner = ?1 AND id = ?2",
                params![owner, rid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|o| o.map(|t| doc(&t)))
    }

    /// The newest id of one owner whose `kind` is `kind`, from the `kind` index: no row is decoded.
    fn marker(&self, owner: &str, kind: &str) -> rusqlite::Result<Option<i64>> {
        let mut st = self.0.prepare_cached(STORE_TEXTS.text("marker"))?;
        st.query_row(params![owner, kind], |r| r.get::<_, Option<i64>>(0))
    }

    /// One page of the ids of one owner strictly between `lo` and `hi` (either open), narrowed to
    /// `kinds` when given, in `order`, and HOW MANY there are in all: no row is decoded and no id
    /// list is built, only the page's ids come back.
    fn ids_page(
        &self,
        owner: &str,
        range: (Option<i64>, Option<i64>),
        kinds: Option<&[String]>,
        desc: bool,
        limit: Option<usize>,
    ) -> rusqlite::Result<(Vec<i64>, usize)> {
        let marks = kinds
            .map(|k| vec!["?"; k.len()].join(","))
            .unwrap_or_default();
        let (page_key, count_key) = if kinds.is_some() {
            ("page_kinds", "count_kinds")
        } else {
            ("page_all", "count_all")
        };
        let mut args: Vec<rusqlite::types::Value> = vec![owner.to_string().into()];
        args.extend(
            kinds
                .into_iter()
                .flatten()
                .map(|k| rusqlite::types::Value::from(k.clone())),
        );
        args.push(range.0.unwrap_or(i64::MIN).into());
        args.push(range.1.unwrap_or(i64::MAX).into());
        let count_sql = STORE_TEXTS.render(count_key, &[("marks", &marks)]);
        let total: i64 = self
            .0
            .prepare_cached(&count_sql)?
            .query_row(rusqlite::params_from_iter(args.iter()), |r| r.get(0))?;
        args.push(
            limit
                .map_or(-1, |l| i64::try_from(l).unwrap_or(i64::MAX))
                .into(),
        );
        let page_sql = STORE_TEXTS.render(
            page_key,
            &[
                ("marks", &marks),
                ("dir", if desc { "DESC" } else { "ASC" }),
            ],
        );
        let mut st = self.0.prepare_cached(&page_sql)?;
        let ids = st
            .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok((ids, usize::try_from(total).unwrap_or(usize::MAX)))
    }

    /// The ids `prune` removes, chosen in SQL: the owner's rows below `before` and the rows named in
    /// `wanted`, except those whose `kind` is in `keep`. A row is decoded only when its `kind` is not
    /// text (and so SQL cannot compare it with `keep` as the exact test does).
    fn doomed(
        &self,
        owner: &str,
        before: Option<i64>,
        wanted: &HashSet<i64>,
        keep: &[Value],
    ) -> rusqlite::Result<HashSet<i64>> {
        let texts: Vec<&str> = keep.iter().filter_map(Value::as_str).collect();
        let null_kept = keep.contains(&Value::Null);
        let marks = vec!["?"; texts.len()].join(",");
        let clause = match (texts.is_empty(), null_kept) {
            (true, false) => String::new(),
            (true, true) => STORE_TEXTS.text("keep_null").to_string(),
            (false, false) => STORE_TEXTS.render("keep_in", &[("marks", &marks)]),
            (false, true) => STORE_TEXTS.render("keep_in_null", &[("marks", &marks)]),
        };
        let mut out: HashSet<i64> = HashSet::new();
        let mut run = |key: &str, bound: i64| -> rusqlite::Result<()> {
            let sql = STORE_TEXTS.render(key, &[("keep", &clause)]);
            let mut args: Vec<rusqlite::types::Value> =
                vec![owner.to_string().into(), bound.into()];
            args.extend(
                texts
                    .iter()
                    .map(|t| rusqlite::types::Value::from((*t).to_string())),
            );
            let mut st = self.0.prepare_cached(&sql)?;
            let found = st
                .query_map(rusqlite::params_from_iter(args), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (i, kind_type) in found {
                if !matches!(kind_type.as_deref(), None | Some("text" | "null")) {
                    let kind = self
                        .row(owner, i)?
                        .and_then(|r| r.get("kind").cloned())
                        .unwrap_or(Value::Null);
                    if keep.contains(&kind) {
                        continue;
                    }
                }
                out.insert(i);
            }
            Ok(())
        };
        if let Some(b) = before {
            run("doomed_before", b)?;
        }
        for w in wanted {
            run("doomed_one", *w)?;
        }
        Ok(out)
    }

    /// The ids of one owner strictly between `lo` and `hi` (either open), ascending.
    fn ids_between(
        &self,
        owner: &str,
        lo: Option<i64>,
        hi: Option<i64>,
    ) -> rusqlite::Result<Vec<i64>> {
        let mut st = self.0.prepare_cached(
            "SELECT id FROM rows WHERE owner = ?1 AND id > ?2 AND id < ?3 ORDER BY id",
        )?;
        let out = st
            .query_map(
                params![owner, lo.unwrap_or(i64::MIN), hi.unwrap_or(i64::MAX)],
                |r| r.get::<_, i64>(0),
            )?
            .collect();
        out
    }

    /// The rows of one owner strictly between `lo` and `hi` (either open),
    /// narrowed in SQL to those whose field `k` equals `v` for every `(k, v)` in
    /// `eq` (a string or an integer) and whose `kind` is one of `kinds`. A
    /// SUPERSET of an exact `match`/`kinds` filter (the caller still applies
    /// that). The json paths are LITERALS — `name` and `parent` then hit their
    /// expression indexes — so a key is pushed down only when it is a plain
    /// label (`[A-Za-z0-9_]`); any other is left to the exact filter.
    fn rows_between(
        &self,
        owner: &str,
        lo: Option<i64>,
        hi: Option<i64>,
        eq: &[(String, Value)],
        kinds: Option<&[String]>,
        only: Option<&[i64]>,
    ) -> rusqlite::Result<HashMap<i64, Row>> {
        let pushed = |k: &str| {
            eq.iter()
                .any(|(x, v)| x == k && (v.is_string() || v.as_i64().is_some()))
        };
        let index = if pushed("name") {
            " INDEXED BY rows_by_name"
        } else if pushed("parent") {
            " INDEXED BY rows_by_parent"
        } else {
            ""
        };
        let mut sql = format!("SELECT id, doc FROM rows{index} WHERE owner = ?");
        let mut args: Vec<rusqlite::types::Value> = vec![owner.to_string().into()];
        if let Some(lo) = lo {
            sql.push_str(" AND id > ?");
            args.push(lo.into());
        }
        if let Some(hi) = hi {
            sql.push_str(" AND id < ?");
            args.push(hi.into());
        }
        for (k, v) in eq {
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let bound: rusqlite::types::Value = match v {
                Value::String(t) => t.clone().into(),
                Value::Number(n) if n.as_i64().is_some() => n.as_i64().expect("checked").into(),
                _ => continue,
            };
            sql.push_str(&format!(" AND json_extract(doc, '$.\"{k}\"') = ?"));
            args.push(bound);
        }
        if let Some(ks) = kinds {
            sql.push_str(" AND json_extract(doc, '$.kind') IN (");
            sql.push_str(&vec!["?"; ks.len()].join(","));
            sql.push(')');
            args.extend(ks.iter().map(|k| rusqlite::types::Value::from(k.clone())));
        }
        // `only`: the ids asked for are one bound JSON array, narrowed in the SQL, so a read of a
        // few ids parses a few documents, not every row of the kinds.
        if let Some(only) = only {
            sql.push(' ');
            sql.push_str(STORE_TEXTS.text("only_ids"));
            args.push(json!(only).to_string().into());
        }
        fn run(
            st: &mut rusqlite::Statement<'_>,
            args: Vec<rusqlite::types::Value>,
        ) -> rusqlite::Result<HashMap<i64, Row>> {
            st.query_map(rusqlite::params_from_iter(args), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .map(|x| x.map(|(i, t)| (i, doc(&t))))
            .collect()
        }
        let mut st = self.0.prepare_cached(&sql)?;
        let out = run(&mut st, args);
        out
    }

    /// A row's refs list, if it carries one.
    fn refs(&self, owner: &str, fold: i64) -> rusqlite::Result<Option<Vec<i64>>> {
        let listed = self
            .0
            .query_row(
                "SELECT 1 FROM ref_lists WHERE owner = ?1 AND fold = ?2",
                params![owner, fold],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !listed {
            return Ok(None);
        }
        let mut st = self.0.prepare_cached(
            "SELECT member FROM fold_refs WHERE owner = ?1 AND fold = ?2 ORDER BY pos",
        )?;
        let ms = st
            .query_map(params![owner, fold], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Some(ms))
    }

    /// ram_store `get`: the row, `refs` appended when it carries a list.
    fn get(&self, owner: &str, rid: i64) -> rusqlite::Result<Option<Row>> {
        let Some(mut out) = self.row(owner, rid)? else {
            return Ok(None);
        };
        if let Some(refs) = self.refs(owner, rid)? {
            out.insert(
                "refs".to_string(),
                Value::Array(refs.into_iter().map(Value::from).collect()),
            );
        }
        Ok(Some(out))
    }

    fn set_refs(&self, owner: &str, fold: i64, members: &[i64]) -> rusqlite::Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO ref_lists (owner, fold) VALUES (?1, ?2)",
            params![owner, fold],
        )?;
        self.0.execute(
            "DELETE FROM fold_refs WHERE owner = ?1 AND fold = ?2",
            params![owner, fold],
        )?;
        for (pos, m) in members.iter().enumerate() {
            self.0.execute(
                "INSERT INTO fold_refs (owner, fold, pos, member) VALUES (?1, ?2, ?3, ?4)",
                params![owner, fold, pos as i64, m],
            )?;
        }
        Ok(())
    }

    /// Put one row's lowercased text into the search index (which keeps trigrams, not the text).
    fn index(&self, owner: &str, rid: i64, text: &str) -> rusqlite::Result<()> {
        self.0
            .execute(STORE_TEXTS.text("text_id_put"), params![owner, rid])?;
        self.0
            .execute(STORE_TEXTS.text("text_put"), params![text.to_lowercase()])?;
        Ok(())
    }

    /// ram_store `insert`: the caller validated every row and every ref.
    fn insert(&self, owner: &str, rows: &[Row]) -> rusqlite::Result<()> {
        for row in rows {
            let Some(rid) = row.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let stored: Row = row
                .iter()
                .filter(|(k, _)| k.as_str() != "refs")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            self.0.execute(
                "INSERT INTO rows (owner, id, doc) VALUES (?1, ?2, ?3)",
                params![owner, rid, to_text(&stored)],
            )?;
            self.index(owner, rid, &text_of(row))?;
        }
        // Refs after every row of the batch is in: a fold may name a member that
        // arrives later in the same batch.
        for row in rows {
            let Some(rid) = row.get("id").and_then(Value::as_i64) else {
                continue;
            };
            if let Some(refs) = row.get("refs").and_then(Value::as_array) {
                let members: Vec<i64> = refs.iter().filter_map(as_id).collect();
                self.set_refs(owner, rid, &members)?;
            }
        }
        Ok(())
    }

    /// ram_store `delete`: DELETE the rows; the FKs cascade to fold refs.
    /// Returns the rows removed.
    fn delete(&self, owner: &str, doomed: &HashSet<i64>) -> rusqlite::Result<usize> {
        let mut rows = 0usize;
        for rid in doomed {
            rows += self.0.execute(
                "DELETE FROM rows WHERE owner = ?1 AND id = ?2",
                params![owner, rid],
            )?;
        }
        Ok(rows)
    }

    fn dump(&self) -> rusqlite::Result<Value> {
        let mut st = self
            .0
            .prepare("SELECT owner, doc FROM rows ORDER BY owner, id")?;
        let rows: Vec<Value> = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .map(|x| {
                x.map(|(owner, t)| {
                    let mut item = Map::new();
                    item.insert("owner".to_string(), Value::from(owner));
                    item.insert("row".to_string(), Value::Object(doc(&t)));
                    Value::Object(item)
                })
            })
            .collect::<rusqlite::Result<_>>()?;
        let mut st = self
            .0
            .prepare("SELECT owner, fold FROM ref_lists ORDER BY owner, fold")?;
        let lists: Vec<(String, i64)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut fold_refs = Vec::new();
        for (owner, fold) in lists {
            let members = self.refs(&owner, fold)?.unwrap_or_default();
            fold_refs.push(json!({"owner": owner, "fold": fold, "members": members}));
        }
        let mut out = Map::new();
        out.insert("rows".to_string(), Value::Array(rows));
        out.insert("fold_refs".to_string(), Value::Array(fold_refs));
        Ok(Value::Object(out))
    }
}

// ─── who is calling (ram_store, rule for rule) ───────────────────────────────

fn guid(kernel: &Arc<Kernel>) -> Option<String> {
    kernel.root().and_then(|r| {
        Some(r.record().meta)
            .and_then(|m| m.get("guid").and_then(Value::as_str).map(str::to_string))
            .filter(|g| !g.is_empty())
    })
}

fn record(kernel: &Arc<Kernel>, id: &AgentId) -> Map<String, Value> {
    kernel
        .resolve_target(id.as_str())
        .map(|a| a.record().meta.clone())
        .unwrap_or_default()
}

/// The agent's own folder (empty when it is gone).
fn own_root(kernel: &Arc<Kernel>, id: &AgentId) -> PathBuf {
    kernel
        .resolve_target(id.as_str())
        .map(|a| a.root_path.clone())
        .unwrap_or_default()
}

/// (key, display) for whoever is calling — the operator (and the kernel's own
/// bookkeeping) as `kernel` — or a refusal. A caller is always local: a call a
/// bridge leg serves is the leg's.
fn caller(kernel: &Arc<Kernel>) -> Result<(String, String), Value> {
    let Some(g) = guid(kernel) else {
        return Err(refusal_hint(
            NOT_FOUND,
            REFUSALS.text("no_guid"),
            REFUSALS.text("no_guid_hint"),
        ));
    };
    // NO ORIGIN SCOPE (work spawned with a bare `tokio::spawn`) is nobody, never
    // the operator: refused before any row is keyed.
    match fantastic_kernel::send::origin_scope() {
        None => Err(refusal_hint(
            NOT_FOUND,
            REFUSALS.text("no_origin"),
            REFUSALS.text("no_origin_hint"),
        )),
        Some(None) => Ok((format!("{g}|{OPERATOR}"), OPERATOR.to_string())),
        Some(Some(origin)) => Ok((format!("{g}|{}", origin.0), origin.0)),
    }
}

/// The `read` reply for `page` (ids in answer order) out of `total` matches: each row whole, and
/// the cursor `next` when the page left some behind.
fn finish_read(
    db: &Db<'_>,
    owner: &str,
    page: Vec<i64>,
    total: usize,
    limit: Option<usize>,
    gone: &AtomicBool,
) -> Result<Value, Value> {
    let next = match (limit, page.last()) {
        (Some(_), Some(last)) if total > page.len() => Value::from(*last),
        _ => Value::Null,
    };
    let mut out = Vec::with_capacity(page.len());
    for i in &page {
        going_on(gone)?;
        if let Some(r) = db.get(owner, *i).map_err(db_err)? {
            out.push(Value::Object(r));
        }
    }
    Ok(json!({"rows": out, "next": next, "total": total}))
}

/// Says, when its call's future is dropped (a cancel, a timeout), that nobody waits any more:
/// a blocking task cannot be aborted, so the statement in it looks at this.
struct CallGone(Arc<AtomicBool>);

impl Drop for CallGone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// How many steps of a reading statement run between two looks at [`CallGone`].
const QUERY_STEPS: i32 = 10_000;

/// What a read looks at between two of its statements: once its call is `gone` it ends there.
fn going_on(gone: &AtomicBool) -> Result<(), Value> {
    if gone.load(Ordering::Relaxed) {
        return Err(refusal(UNHANDLED, STORE_TEXTS.text("call_gone")));
    }
    Ok(())
}

/// `query`, run: one read-only statement over a file of `allowed` (the record's `query_allow`, resolved).
/// It stops once `gone` says its call is.
fn query_run(
    allowed: Vec<(String, Result<PathBuf, String>)>,
    a: &verbs::Query,
    gone: Arc<AtomicBool>,
) -> Value {
    let bad = |arg: &str, msg: String| {
        let mut r = refusal(BAD_ARG, REFUSALS.render("query_bad", &[("msg", &msg)]));
        with(&mut r, "arg", json!(arg));
        r
    };
    let Some((_, resolved)) = allowed.into_iter().find(|(f, _)| *f == a.db) else {
        let mut r = refusal_hint(
            NOT_ALLOWED,
            REFUSALS.render("query_not_allowed", &[("db", &format!("{:?}", a.db))]),
            REFUSALS.text("query_not_allowed_hint"),
        );
        with(&mut r, "arg", json!("db"));
        return r;
    };
    let path = match resolved {
        Ok(p) => p,
        Err(e) => return bad("db", e),
    };
    if !path.is_file() {
        let mut r = refusal(
            NOT_FOUND,
            REFUSALS.render("query_no_file", &[("db", &format!("{:?}", a.db))]),
        );
        with(&mut r, "arg", json!("db"));
        return r;
    }
    let limit = a.limit.unwrap_or(QUERY_LIMIT_DEFAULT);
    if limit == 0 {
        return bad("limit", REFUSALS.text("query_limit").to_string());
    }
    let limit = limit.min(QUERY_LIMIT_MAX) as usize;
    let mut binds: Vec<rusqlite::types::Value> = Vec::new();
    for p in a.params.iter().flatten() {
        binds.push(match p {
            Value::Null => rusqlite::types::Value::Null,
            Value::Bool(b) => rusqlite::types::Value::Integer(i64::from(*b)),
            Value::Number(n) => match n.as_i64() {
                Some(i) => rusqlite::types::Value::Integer(i),
                None => match n.as_f64() {
                    Some(f) => rusqlite::types::Value::Real(f),
                    None => {
                        return bad(
                            "params",
                            REFUSALS.render("query_param_number", &[("n", &n.to_string())]),
                        )
                    }
                },
            },
            Value::String(s) => rusqlite::types::Value::Text(s.clone()),
            _ => return bad("params", REFUSALS.text("query_param_kind").to_string()),
        });
    }
    let conn = match Connection::open_with_flags(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(e) => {
            // SQLite's words alone: the library adds the host path, the entry names the file
            let e = e.to_string().replace(&format!(": {}", path.display()), "");
            return bad(
                "db",
                REFUSALS.render(
                    "query_cannot_open",
                    &[("db", &format!("{:?}", a.db)), ("e", &e)],
                ),
            );
        }
    };
    if let Err(e) = conn.pragma_update(None, "query_only", "ON") {
        return db_err(e);
    }
    let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
    conn.progress_handler(QUERY_STEPS, Some(move || gone.load(Ordering::Relaxed)));
    // Only reads: a select's own reads and functions. Anything else (a write, ATTACH, a pragma) is refused as the statement is prepared.
    conn.authorizer(Some(|ctx: rusqlite::hooks::AuthContext<'_>| {
        use rusqlite::hooks::{AuthAction, Authorization};
        match ctx.action {
            AuthAction::Select
            | AuthAction::Read { .. }
            | AuthAction::Function { .. }
            | AuthAction::Recursive => Authorization::Allow,
            _ => Authorization::Deny,
        }
    }));
    // One statement: the batch yields a second one when there is one.
    let mut batch = rusqlite::Batch::new(&conn, &a.sql);
    let denied = |e: &rusqlite::Error| match e {
        rusqlite::Error::SqlInputError { error, .. } => {
            error.code == rusqlite::ErrorCode::AuthorizationForStatementDenied
        }
        rusqlite::Error::SqliteFailure(e, _) => {
            e.code == rusqlite::ErrorCode::AuthorizationForStatementDenied
        }
        _ => false,
    };
    let mut stmt = match batch.next() {
        Ok(Some(s)) => s,
        Ok(None) => return bad("sql", REFUSALS.text("query_no_statement").to_string()),
        Err(e) if denied(&e) => return bad("sql", REFUSALS.text("query_read_only").to_string()),
        Err(e) => return bad("sql", e.to_string()),
    };
    match batch.next() {
        Ok(None) => {}
        Ok(Some(_)) => return bad("sql", REFUSALS.text("query_one_statement").to_string()),
        Err(e) if denied(&e) => {
            return bad("sql", REFUSALS.text("query_one_statement").to_string())
        }
        Err(e) => {
            return bad(
                "sql",
                REFUSALS.render("query_one_statement_err", &[("e", &e.to_string())]),
            )
        }
    }
    if !stmt.readonly() {
        return bad("sql", REFUSALS.text("query_read_only").to_string());
    }
    if stmt.parameter_count() != binds.len() {
        return bad(
            "params",
            REFUSALS.render(
                "query_placeholders",
                &[
                    ("have", &stmt.parameter_count().to_string()),
                    ("got", &binds.len().to_string()),
                ],
            ),
        );
    }
    let columns: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut rows = match stmt.query(rusqlite::params_from_iter(binds.iter())) {
        Ok(r) => r,
        Err(e) => return bad("sql", e.to_string()),
    };
    let mut out: Vec<Value> = Vec::new();
    let mut truncated = false;
    loop {
        match rows.next() {
            Ok(Some(row)) => {
                if out.len() == limit {
                    truncated = true;
                    break;
                }
                let mut cells = Vec::with_capacity(columns.len());
                for i in 0..columns.len() {
                    cells.push(match row.get_ref(i) {
                        Ok(rusqlite::types::ValueRef::Null) => Value::Null,
                        Ok(rusqlite::types::ValueRef::Integer(n)) => json!(n),
                        Ok(rusqlite::types::ValueRef::Real(f)) => json!(f),
                        Ok(rusqlite::types::ValueRef::Text(t)) => {
                            Value::from(String::from_utf8_lossy(t).into_owned())
                        }
                        Ok(rusqlite::types::ValueRef::Blob(b)) => json!({"bytes": b.len()}),
                        Err(e) => return bad("sql", e.to_string()),
                    });
                }
                out.push(Value::Array(cells));
            }
            Ok(None) => break,
            Err(e) => return bad("sql", e.to_string()),
        }
    }
    json!({"columns": columns, "rows": out, "truncated": truncated})
}

// ─── folds ───────────────────────────────────────────────────────────────────

fn fold_closure(db: &Db<'_>, owner: &str, fold: i64) -> rusqlite::Result<HashSet<i64>> {
    let mut out: HashSet<i64> = HashSet::new();
    let mut stack = vec![fold];
    while let Some(x) = stack.pop() {
        if !out.insert(x) {
            continue;
        }
        if let Some(refs) = db.refs(owner, x)? {
            stack.extend(refs);
        }
    }
    Ok(out)
}

/// Where the file is: `path` by the kernel's one rule ([`Kernel::record_root`]:
/// `@state/…` under the state folder, `@self/…` under the agent's own folder
/// `own`, else under the work folder). A kernel without folders has nowhere
/// durable to put it — refused.
pub fn resolve_path(
    rec: &Map<String, Value>,
    kernel: &Kernel,
    own: &Path,
) -> Result<PathBuf, String> {
    // the record was checked against its declaration (`record.rs`) when it was written
    let raw = serde_json::from_value::<record::Record>(Value::Object(rec.clone()))
        .map_err(|e| REFUSALS.render("record_path", &[("e", &e.to_string())]))?
        .path;
    if kernel.storage.is_in_memory() {
        return Err(REFUSALS.text("no_disk").to_string());
    }
    let (work, rel) = kernel
        .record_root(&raw, own)
        .map_err(|e| REFUSALS.render("path_root", &[("e", &e)]))?;
    let path = Path::new(&rel);
    // Clamp the path: the deepest part of the path that exists is
    // followed through its symlinks and must still lie under the real base —
    // a `stores -> /elsewhere` link must not carry the file out of its folder.
    let escapes = || {
        REFUSALS.render(
            "path_escapes",
            &[("path", &format!("{:?}", path.display().to_string()))],
        )
    };
    let base = work.canonicalize().map_err(|e| path_io(&work, &e))?;
    let joined = base.join(path);
    let mut probe = joined.as_path();
    while probe.symlink_metadata().is_err() {
        probe = probe.parent().ok_or_else(escapes)?;
    }
    let real = probe.canonicalize().map_err(|_| escapes())?;
    if !real.starts_with(&base) {
        return Err(escapes());
    }
    let rest = joined.strip_prefix(probe).map_err(|_| escapes())?;
    Ok(if rest.as_os_str().is_empty() {
        real
    } else {
        real.join(rest)
    })
}

/// The `sqlite_store.tools` bundle. Its connections are the KERNEL'S state
/// ([`Conns`]), not the bundle's: the host closes them after the kernel's
/// last flush ([`close_all`]).
#[derive(Default)]
pub struct SqliteStoreBundle;

/// How long a statement waits for a lock another connection holds on the file.
const BUSY: std::time::Duration = std::time::Duration::from_secs(5);

/// The most read-only connections a store keeps open while no one reads.
const IDLE_READERS: usize = 8;

/// The most calls of one kernel that read at once: each has a connection of its own, which is three
/// open files, and a process may be allowed no more than 256.
const READERS: usize = 32;

/// One store's file, open.
struct Store {
    path: PathBuf,
    /// The read-only connections no read uses now. Dropped before the writer (fields are, in this
    /// order): only the writer, closed last, folds the WAL into the file and removes it.
    readers: Mutex<Vec<Connection>>,
    /// The one connection that writes.
    writer: Mutex<Connection>,
    /// A prune's text may still stand in the WAL ([`Self::fold`]). Set and cleared by the holder
    /// of `writer`.
    unfolded: AtomicBool,
    /// A task waits for `writer` to make the fold ([`Self::pages_left`]).
    fold_waits: AtomicBool,
}

impl Store {
    /// A read-only connection for one read, open already or opened now.
    fn reader(&self) -> rusqlite::Result<Connection> {
        let idle = self.readers.lock().expect("sqlite_store poisoned").pop();
        if let Some(c) = idle {
            return Ok(c);
        }
        let c = Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        c.busy_timeout(BUSY)?;
        Ok(c)
    }

    /// The read on `c` is over: it is kept for the next one.
    fn read_ended(self: &Arc<Self>, c: Connection) {
        let mut idle = self.readers.lock().expect("sqlite_store poisoned");
        if idle.len() < IDLE_READERS {
            idle.push(c);
        }
        drop(idle);
        self.pages_left();
    }

    /// A read has left the pages it held: a fold it was in the way of is made, as a task of its
    /// own, for the writing connection may be in use and the read's answer waits for no write.
    /// One such task waits, however many reads end meanwhile.
    fn pages_left(self: &Arc<Self>) {
        if self.unfolded.load(Ordering::Acquire) && !self.fold_waits.swap(true, Ordering::AcqRel) {
            let store = Arc::clone(self);
            tokio::task::spawn_blocking(move || {
                let writer = store.writer.lock();
                // a read that ends from here on has a task of its own: this fold may meet it
                store.fold_waits.swap(false, Ordering::AcqRel);
                if let Ok(writer) = writer {
                    store.fold(&writer);
                }
            });
        }
    }

    /// What a prune removed (text, or an image alone) leaves the disk too, not only the tables:
    /// the WAL is folded into the file and truncated. A read under way still needs the old
    /// pages: then nothing waits, and that read's end has it made ([`Self::pages_left`]).
    fn fold(&self, writer: &Connection) {
        if !self.unfolded.load(Ordering::Acquire) {
            return;
        }
        let _ = writer.busy_timeout(std::time::Duration::ZERO);
        let busy = writer.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            r.get::<_, i64>(0)
        });
        let _ = writer.busy_timeout(BUSY);
        // said only once it is made: a read that ends before this finds it still to be made
        if matches!(busy, Ok(0)) {
            self.unfolded.store(false, Ordering::Release);
        }
    }
}

/// The open stores by their agent, kept on the kernel; and per store the lock its file is
/// opened under, so callers that come together open it once.
#[derive(Default)]
struct Conns(
    Mutex<HashMap<String, Arc<Store>>>,
    Mutex<HashMap<String, Arc<Mutex<()>>>>,
);

impl Conns {
    fn get(&self, id: &AgentId) -> Option<Arc<Store>> {
        let open = self.0.lock().expect("sqlite_store poisoned");
        open.get(&id.0).map(Arc::clone)
    }

    /// Every open store.
    fn open(&self) -> Vec<Arc<Store>> {
        let open = self.0.lock().expect("sqlite_store poisoned");
        open.values().map(Arc::clone).collect()
    }
}

/// The turns of the calls that read, for all stores of one kernel ([`READERS`]).
struct Turns(Arc<tokio::sync::Semaphore>);

impl Default for Turns {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(READERS)))
    }
}

const TURNS: &str = "sqlite_store.turns";

const CONNS: &str = "sqlite_store.conns";

fn conns(kernel: &Kernel) -> Arc<Conns> {
    kernel.extension::<Conns>(CONNS)
}

/// Run `f` on the blocking pool; a panic in it is a refusal, not a dead caller.
async fn blocking(f: impl FnOnce() -> Value + Send + 'static) -> Value {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => refusal(
            UNHANDLED,
            STORE_TEXTS.render("store_task_failed", &[("why", &e.to_string())]),
        ),
    }
}

/// Close every store `kernel` opened: checkpoint its WAL into the file
/// (`TRUNCATE`) and drop its connections, so a stopped kernel leaves only the
/// `.db`. For AFTER `Kernel::shutdown` — its teardown walk ([`Bundle::on_shutdown`])
/// runs before the final flush, which still writes rows. Returns one line per
/// store that could not checkpoint.
pub fn close_all(kernel: &Kernel) -> Vec<String> {
    close_all_within(
        kernel,
        std::time::Duration::from_secs_f64(fantastic_kernel::kernel::SHUTDOWN_VERB_TIMEOUT),
    )
}

/// [`close_all`], giving a store `wait` to end its calls: a store a read or a prune still
/// uses past that is left open, and named in the lines returned (SQLite recovers its WAL on the
/// next open).
fn close_all_within(kernel: &Kernel, wait: std::time::Duration) -> Vec<String> {
    let all: Vec<(String, Arc<Store>)> = conns(kernel)
        .0
        .lock()
        .expect("sqlite_store poisoned")
        .drain()
        .collect();
    let until = std::time::Instant::now() + wait;
    let mut errs = Vec::new();
    for (id, mut store) in all {
        // each call that runs holds the store: with the last of them ended, it is this one's
        let ended = loop {
            match Arc::try_unwrap(store) {
                Ok(s) => break Some(s),
                Err(used) if std::time::Instant::now() < until => {
                    store = used;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break None,
            }
        };
        let Some(store) = ended else {
            errs.push(STORE_TEXTS.render(
                "close_busy",
                &[("id", &id), ("secs", &format!("{:.0}", wait.as_secs_f64()))],
            ));
            continue;
        };
        // the readers first: the last connection to close takes the WAL's file with it
        drop(store.readers);
        let c = store
            .writer
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Err(e) = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())) {
            errs.push(format!("sqlite_store {id}: checkpoint: {e}"));
        }
    }
    errs
}

impl SqliteStoreBundle {
    /// The store, its file opened (and the schema ensured) on first use.
    fn store(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Result<Arc<Store>, Value> {
        let all = conns(kernel);
        if let Some(s) = all.get(id) {
            return Ok(s);
        }
        let opening = Arc::clone(
            all.1
                .lock()
                .expect("sqlite_store poisoned")
                .entry(id.0.clone())
                .or_default(),
        );
        // a panic in another caller's open left nothing half done here
        let _one = opening
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(s) = all.get(id) {
            return Ok(s);
        }
        let path =
            resolve_path(&record(kernel, id), kernel, &own_root(kernel, id)).map_err(|e| {
                let mut r = refusal(BAD_ARG, e);
                with(&mut r, "arg", json!("path"));
                r
            })?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| refusal(UNHANDLED, path_io(dir, &e)))?;
        }
        let c = Connection::open(&path).map_err(db_err)?;
        // first: switching to WAL takes a lock another opener may hold for a moment
        c.busy_timeout(BUSY).map_err(db_err)?;
        c.pragma_update(None, "journal_mode", "WAL")
            .map_err(db_err)?;
        let sync = match serde_json::from_value::<record::Record>(Value::Object(record(kernel, id)))
        {
            Ok(r) => r.synchronous,
            Err(e) => {
                return Err(refusal(
                    BAD_ARG,
                    REFUSALS.render("record_bad", &[("e", &e.to_string())]),
                ))
            }
        };
        let sync = match sync.unwrap_or(record::Synchronous::Normal) {
            record::Synchronous::Normal => "NORMAL",
            record::Synchronous::Full => "FULL",
        };
        c.pragma_update(None, "synchronous", sync).map_err(db_err)?;
        // A deleted row's bytes are zeroed in place, not left in a free page.
        c.pragma_update(None, "secure_delete", "ON")
            .map_err(db_err)?;
        let old_index = c
            .query_row(STORE_TEXTS.text("text_idx_sql"), [], |r| {
                r.get::<_, String>(0)
            })
            .ok()
            .filter(|sql| !sql.contains("contentless_delete"));
        if old_index.is_some() {
            // A database whose index still holds its own copy of the text: built again, once.
            // Drop, schema and re-insert are ONE transaction, so a failure rolls all back and the next open retries.
            c.execute_batch(STORE_TEXTS.text("text_idx_drop"))
                .map_err(db_err)?;
            let done = c
                .execute_batch(STORE_TEXTS.text("schema"))
                .and_then(|()| reindex(&c))
                .and_then(|()| c.execute_batch("COMMIT"));
            if let Err(e) = done {
                let _ = c.execute_batch("ROLLBACK");
                return Err(db_err(e));
            }
        } else {
            c.execute_batch(STORE_TEXTS.text("schema"))
                .map_err(db_err)?;
        }
        let store = Store {
            path,
            readers: Mutex::default(),
            writer: Mutex::new(c),
            // a run that was killed, or stopped beside a read, may have left it to be made
            unfolded: AtomicBool::new(true),
            fold_waits: AtomicBool::new(false),
        };
        store.fold(&store.writer.lock().expect("sqlite_store poisoned"));
        let store = Arc::new(store);
        all.0
            .lock()
            .expect("sqlite_store poisoned")
            .insert(id.0.clone(), Arc::clone(&store));
        Ok(store)
    }

    /// A WRITE: run `f` in ONE transaction on the writing connection, under its lock, on the
    /// BLOCKING pool: a slow statement holds a pool thread and the caller's task yields, so no
    /// runtime worker is parked behind the store. A refusal rolls back.
    async fn tx<F>(&self, id: &AgentId, kernel: &Arc<Kernel>, f: F) -> Value
    where
        F: FnOnce(&Db<'_>) -> Result<Value, Value> + Send + 'static,
    {
        self.tx_folding(id, kernel, f, false).await
    }

    /// [`Self::tx`]; with `fold_wal`, a commit is followed, under the same hold of the connection,
    /// by [`Store::fold`].
    async fn tx_folding<F>(&self, id: &AgentId, kernel: &Arc<Kernel>, f: F, fold_wal: bool) -> Value
    where
        F: FnOnce(&Db<'_>) -> Result<Value, Value> + Send + 'static,
    {
        let (id, kernel) = (id.clone(), Arc::clone(kernel));
        blocking(move || {
            let store = match SqliteStoreBundle.store(&id, &kernel) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let mut c = store
                .writer
                .lock()
                .expect("sqlite_store connection poisoned");
            let tx = match c.transaction() {
                Ok(t) => t,
                Err(e) => return db_err(e),
            };
            let out = f(&Db(&tx));
            match out {
                Ok(v) => match tx.commit() {
                    Ok(()) => {
                        if fold_wal {
                            store.unfolded.store(true, Ordering::Release);
                        }
                        store.fold(&c);
                        v
                    }
                    Err(e) => db_err(e),
                },
                Err(refused) => {
                    let _ = tx.rollback();
                    refused
                }
            }
        })
        .await
    }

    /// A READ: run `f` in ONE transaction on a read-only connection of its own, on the BLOCKING
    /// pool. No write waits for it and it waits for none, only for its turn when [`READERS`] others
    /// read; it sees every row saved before it began.
    /// With its caller gone its statement stops, and `f` stops between two ([`going_on`]).
    async fn reading<F>(&self, id: &AgentId, kernel: &Arc<Kernel>, f: F) -> Value
    where
        F: FnOnce(&Db<'_>, &AtomicBool) -> Result<Value, Value> + Send + 'static,
    {
        let (id, kernel) = (id.clone(), Arc::clone(kernel));
        let gone = Arc::new(AtomicBool::new(false));
        let _call = CallGone(Arc::clone(&gone));
        let turns = Arc::clone(&kernel.extension::<Turns>(TURNS).0);
        let turn = turns.acquire_owned().await;
        blocking(move || {
            let _turn = turn;
            let store = match SqliteStoreBundle.store(&id, &kernel) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let mut c = match store.reader() {
                Ok(c) => c,
                Err(e) => return db_err(e),
            };
            let over = Arc::clone(&gone);
            c.progress_handler(QUERY_STEPS, Some(move || over.load(Ordering::Relaxed)));
            let out = match c.transaction() {
                Ok(tx) => f(&Db(&tx), &gone).unwrap_or_else(|refused| refused),
                Err(e) => db_err(e),
            };
            c.progress_handler(0, None::<fn() -> bool>);
            store.read_ended(c);
            out
        })
        .await
    }

    /// The files in `query_allow` as written, each resolved by [`resolve_path`] (the same rules as `path`).
    fn allowed(
        &self,
        id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Vec<(String, Result<PathBuf, String>)> {
        let rec = record(kernel, id);
        let own = own_root(kernel, id);
        rec.get("query_allow")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|f| {
                let mut one = Map::new();
                one.insert("path".to_string(), Value::from(f));
                let r = resolve_path(&one, kernel, &own).map_err(|e| {
                    // `resolve_path` speaks of `path`, and may carry a host path
                    let e = e.replace("`path`", "`query_allow`");
                    let host_path =
                        e.starts_with("sqlite_store: /") || e.contains(&own.display().to_string());
                    if host_path {
                        REFUSALS.text("query_allow_unresolved").to_string()
                    } else {
                        e
                    }
                });
                (f.to_string(), r)
            })
            .collect()
    }

    /// `query` opens its own read-only connection and may run long: on the blocking pool.
    async fn query(&self, id: &AgentId, a: verbs::Query, kernel: &Arc<Kernel>) -> Value {
        let gone = Arc::new(AtomicBool::new(false));
        let _call = CallGone(Arc::clone(&gone));
        let all = conns(kernel);
        let (id, k) = (id.clone(), Arc::clone(kernel));
        blocking(move || {
            let allowed = SqliteStoreBundle.allowed(&id, &k);
            let out = query_run(allowed, &a, gone);
            // the file may be an open store's own
            all.open().iter().for_each(Store::pages_left);
            out
        })
        .await
    }

    async fn reflect(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Value {
        let rec = record(kernel, id);
        let counts = self
            .reading(id, kernel, |db, _| {
                let q = |sql: &str| {
                    db.0.query_row(sql, [], |r| r.get::<_, i64>(0))
                        .map_err(db_err)
                };
                Ok(json!([
                    q("SELECT COUNT(DISTINCT owner) FROM rows")?,
                    q("SELECT COUNT(*) FROM rows")?,
                ]))
            })
            .await;
        let n = |i: usize| counts.get(i).cloned().unwrap_or(Value::Null);
        let mut out = Map::new();
        out.insert("id".to_string(), Value::from(id.0.clone()));
        out.insert("sentence".to_string(), Value::from(MAN));
        out.insert("durable".to_string(), Value::Bool(true));
        out.insert(
            "path".to_string(),
            rec.get("path").cloned().unwrap_or(Value::Null),
        );
        out.insert("owners".to_string(), n(0));
        out.insert("rows".to_string(), n(1));
        if counts.get("error").is_some() {
            out.insert(
                "error".to_string(),
                counts.get("error").cloned().unwrap_or(Value::Null),
            );
        }
        out.insert("optional_verbs".to_string(), json!(["search"]));
        // the allowlist `query` reads, as (file, size) rows; a file not there yet has no size
        let (id, k) = (id.clone(), Arc::clone(kernel));
        let allow = blocking(move || {
            let sized = |(file, p): (String, Result<PathBuf, String>)| {
                let size = p
                    .ok()
                    .and_then(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len());
                json!({"file": file, "size": size})
            };
            let files = SqliteStoreBundle.allowed(&id, &k);
            files.into_iter().map(sized).collect()
        })
        .await;
        out.insert("query_allow".to_string(), allow);
        Value::Object(out)
    }

    async fn append(&self, id: &AgentId, a: verbs::Append, kernel: &Arc<Kernel>) -> Value {
        let (owner, who) = match caller(kernel) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let k = Arc::clone(kernel);
        self.tx(id, kernel, move |db| {
            may_write(&k, &who)?;
            let staged = stage_rows(&a.rows, || k.mint_id())?;
            let batch: HashSet<i64> = staged
                .iter()
                .filter_map(|r| r.get("id").and_then(as_id))
                .collect();
            for r in &staged {
                let rid = r.get("id").and_then(Value::as_i64).unwrap_or(0);
                if db.has(&owner, rid).map_err(db_err)? {
                    let mut e = refusal(
                        EXISTS,
                        REFUSALS.render("append_exists", &[("rid", &rid.to_string())]),
                    );
                    with(&mut e, "id", json!(rid));
                    return Err(e);
                }
            }
            for r in &staged {
                let Some(list) = row_refs(r) else {
                    continue;
                };
                let rid = r.get("id").and_then(Value::as_i64).unwrap_or(0);
                let mut missing_refs: Vec<Value> = Vec::new();
                for m in list {
                    let held = match as_id(m) {
                        Some(i) => db.has(&owner, i).map_err(db_err)? || batch.contains(&i),
                        None => false,
                    };
                    if !held {
                        missing_refs.push(m.clone());
                    }
                }
                if !missing_refs.is_empty() {
                    let mut e = refusal(
                        NOT_FOUND,
                        REFUSALS.render(
                            "append_missing_refs",
                            &[
                                ("rid", &rid.to_string()),
                                ("refs", &py_repr_value(&Value::Array(missing_refs))),
                            ],
                        ),
                    );
                    with(&mut e, "arg", json!("rows"));
                    return Err(e);
                }
            }
            let ids: Vec<Value> = staged
                .iter()
                .map(|r| r.get("id").cloned().unwrap_or(Value::Null))
                .collect();
            let n = staged.len();
            db.insert(&owner, &staged).map_err(db_err)?;
            Ok(json!({"ids": ids, "appended": n}))
        })
        .await
    }

    async fn read(&self, id: &AgentId, a: verbs::Read, kernel: &Arc<Kernel>) -> Value {
        let (owner, _) = match caller(kernel) {
            Ok(o) => o,
            Err(r) => return r,
        };
        self.reading(id, kernel, move |db, gone| {
            let flk = a.from_last_kind.as_deref();
            let after = a.after;
            let before = a.before;
            let desc = a.order == Some(verbs::Order::Desc);
            // THE ID BOUNDS IN THE SQL, before any row is read: `after`/`before`
            // only look at ids, so a cursor read ("what came after my newest row")
            // costs the rows after the cursor, not the owner's whole history.
            // `from_last_kind` bounds from below at its marker: the newest row of
            // that kind, found in the `kind` index. The same bounds are applied
            // again below — idempotent.
            let (lo, hi) = if let Some(flk) = flk {
                (
                    db.marker(&owner, flk)
                        .map_err(db_err)?
                        .map(|m| m.saturating_sub(1)),
                    None,
                )
            } else {
                match (desc, after) {
                    (true, Some(a)) => (None, Some(before.map_or(a, |b| b.min(a)))),
                    (false, Some(a)) => (Some(a), before),
                    _ => (None, before),
                }
            };
            // Rows are decoded only when a filter reads them, and only the ids
            // still in play.
            let needs_rows = a.kinds.is_some() || a.r#match.as_ref().is_some_and(|m| !m.is_empty());
            let kinds: Option<Vec<String>> = a.kinds.as_ref().and_then(|k| {
                let s: Vec<String> = k
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect();
                (s.len() == k.len() && !s.is_empty()).then_some(s)
            });
            let no_match = a.r#match.as_ref().is_none_or(|m| m.is_empty());
            // `kinds` alone (every kind a string): the ids come from the index and the filter is exact.
            let kinds_exact = no_match && kinds.is_some();
            // Only ids decide the answer: the page and the total come from SQL (a `LIMIT` and a
            // count), so a pager walking the owner never lists the ids it has passed.
            if flk.is_none() && a.ids.is_none() && (kinds_exact || !needs_rows) {
                let limit = a.limit.map(|l| usize::try_from(l).unwrap_or(usize::MAX));
                let (page, total) = db
                    .ids_page(
                        &owner,
                        (lo, hi),
                        kinds.as_deref().filter(|_| kinds_exact),
                        desc,
                        limit,
                    )
                    .map_err(db_err)?;
                return finish_read(db, &owner, page, total, limit, gone);
            }
            let (mut ids, rows) = if !needs_rows {
                (
                    db.ids_between(&owner, lo, hi).map_err(db_err)?,
                    HashMap::new(),
                )
            } else {
                // SQLite narrows by the `match` fields (strings, integers) and the
                // `kinds` first — a superset of the exact filter below, which still
                // decides — so the kernel's per-send lookups (`{kinds:[call],
                // match:{name}}`, `{kinds:[settle], match:{parent}}`) are index hits.
                let eq: Vec<(String, Value)> = a
                    .r#match
                    .as_ref()
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                    .unwrap_or_default();
                let rows = db
                    .rows_between(&owner, lo, hi, &eq, kinds.as_deref(), a.ids.as_deref())
                    .map_err(db_err)?;
                let mut ids: Vec<i64> = rows.keys().copied().collect();
                ids.sort_unstable();
                (ids, rows)
            };
            let row_of = |i: &i64| rows.get(i).cloned().unwrap_or_default();
            if let Some(kinds) = a.kinds.as_ref().filter(|_| !kinds_exact) {
                ids.retain(|i| {
                    kinds.contains(&row_of(i).get("kind").cloned().unwrap_or(Value::Null))
                });
            }
            if let Some(m) = a.r#match.as_ref() {
                ids.retain(|i| {
                    let r = row_of(i);
                    m.iter().all(|(k, v)| r.get(k).unwrap_or(&Value::Null) == v)
                });
            }
            if let Some(want) = &a.ids {
                let wanted: HashSet<i64> = want.iter().copied().collect();
                ids.retain(|i| wanted.contains(i));
            }
            if desc {
                ids.reverse();
                if let Some(after) = after {
                    ids.retain(|i| *i < after);
                }
            } else if let Some(after) = after {
                ids.retain(|i| *i > after);
            }
            if let Some(b) = before {
                ids.retain(|i| *i < b);
            }
            let total = ids.len();
            let limit = a.limit.map(|l| usize::try_from(l).unwrap_or(usize::MAX));
            let page: Vec<i64> = match limit {
                Some(l) => ids.iter().take(l).copied().collect(),
                None => ids,
            };
            finish_read(db, &owner, page, total, limit, gone)
        })
        .await
    }

    async fn search(&self, id: &AgentId, a: verbs::Search, kernel: &Arc<Kernel>) -> Value {
        let q = py_strip(&a.query).to_lowercase();
        let (owner, _) = match caller(kernel) {
            Ok(o) => o,
            Err(r) => return r,
        };
        self.reading(id, kernel, move |db, gone| {
            let mut ids = db.ids(&owner).map_err(db_err)?;
            if let Some(want) = a.ids.as_ref() {
                let mut scope: HashSet<i64> = HashSet::new();
                for rid in want {
                    scope.extend(fold_closure(db, &owner, *rid).map_err(db_err)?);
                }
                ids.retain(|i| scope.contains(i));
            }
            // THE INDEX picks the candidate rows (a trigram phrase MATCH = substring).
            let hits: HashSet<i64> = {
                // The contentless index answers a phrase of three characters or more; a shorter
                // query has no trigram to look up, so every row is a candidate and the line scan decides.
                let found = if q.chars().count() >= 3 {
                    let mut st =
                        db.0.prepare_cached(STORE_TEXTS.text("text_match"))
                            .map_err(db_err)?;
                    let found = st
                        .query_map(
                            params![owner, format!("\"{}\"", q.replace('"', "\"\""))],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(db_err)?
                        .collect::<rusqlite::Result<HashSet<i64>>>()
                        .map_err(db_err)?;
                    found
                } else {
                    let mut st =
                        db.0.prepare_cached(STORE_TEXTS.text("text_ids_of"))
                            .map_err(db_err)?;
                    let found = st
                        .query_map(params![owner], |r| r.get::<_, i64>(0))
                        .map_err(db_err)?
                        .collect::<rusqlite::Result<HashSet<i64>>>()
                        .map_err(db_err)?;
                    found
                };
                found
            };
            let limit = usize::try_from(a.limit).unwrap_or(usize::MAX);
            let width = usize::try_from(a.width).unwrap_or(usize::MAX);
            let mut matches: Vec<Value> = Vec::new();
            let mut total = 0usize;
            for i in &ids {
                if !hits.contains(i) {
                    continue;
                }
                going_on(gone)?;
                let Some(row) = db.row(&owner, *i).map_err(db_err)? else {
                    continue;
                };
                let text = text_of(&row);
                for (n, line) in py_splitlines(&text).into_iter().enumerate() {
                    if line.to_lowercase().contains(&q) {
                        total += 1;
                        if matches.len() < limit {
                            let shown: String = py_strip(line).chars().take(width).collect();
                            matches.push(json!({"id": i, "line": n + 1, "text": shown}));
                        }
                    }
                }
            }
            let truncated = total > matches.len();
            Ok(json!({"matches": matches, "total": total, "truncated": truncated}))
        })
        .await
    }

    async fn prune(&self, id: &AgentId, a: verbs::Prune, kernel: &Arc<Kernel>) -> Value {
        let (owner, _) = match caller(kernel) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let wanted: HashSet<i64> = a.ids.iter().flatten().copied().collect();
        let keep: Vec<Value> = a.keep.clone().unwrap_or_default();
        let before = a.before_id;
        let all_below = prunes_all_below(&a);
        // the WAL still holds the old frames: the commit is followed by a fold
        self.tx_folding(
            id,
            kernel,
            move |db| {
                // the doomed ids are chosen in SQL: no document is loaded to test its `kind`
                let doomed = db.doomed(&owner, before, &wanted, &keep).map_err(db_err)?;
                let n = db.delete(&owner, &doomed).map_err(db_err)?;
                if all_below && !db.any(&owner).map_err(db_err)? {
                    db.0.execute("DELETE FROM blobs WHERE owner = ?1", params![owner])
                        .map_err(db_err)?;
                }
                Ok(json!({"pruned": n}))
            },
            true,
        )
        .await
    }

    /// ram_store `copy`, in one transaction: the kernel's check first, then the
    /// rows of `from` (or only `ids`) under `to`, ids and folds kept, all or none.
    async fn copy(&self, id: &AgentId, a: verbs::CopyRows, kernel: &Arc<Kernel>) -> Value {
        if let Err(r) = caller(kernel) {
            return r;
        }
        if let Err(r) = may_copy(kernel, &a) {
            return r;
        }
        let g = guid(kernel).unwrap_or_default();
        let (from, to) = (format!("{g}|{}", a.from), format!("{g}|{}", a.to));
        let k = Arc::clone(kernel);
        self.tx(id, kernel, move |db| {
            may_write(&k, &a.to)?;
            let mut ids = db.ids(&from).map_err(db_err)?;
            if let Some(want) = &a.ids {
                let wanted: HashSet<i64> = want.iter().copied().collect();
                ids.retain(|i| wanted.contains(i));
            }
            let batch: HashSet<i64> = ids.iter().copied().collect();
            for rid in &ids {
                if db.has(&to, *rid).map_err(db_err)? {
                    let mut e = refusal(
                        EXISTS,
                        REFUSALS.render("copy_exists", &[("rid", &rid.to_string()), ("to", &a.to)]),
                    );
                    with(&mut e, "id", json!(rid));
                    return Err(e);
                }
            }
            let mut rows: Vec<Row> = Vec::with_capacity(ids.len());
            for rid in &ids {
                if let Some(r) = db.get(&from, *rid).map_err(db_err)? {
                    rows.push(r);
                }
            }
            for r in &rows {
                let Some(list) = row_refs(r) else {
                    continue;
                };
                let rid = r.get("id").and_then(Value::as_i64).unwrap_or(0);
                let mut missing_refs: Vec<Value> = Vec::new();
                for m in list {
                    let held = match as_id(m) {
                        Some(i) => batch.contains(&i) || db.has(&to, i).map_err(db_err)?,
                        None => false,
                    };
                    if !held {
                        missing_refs.push(m.clone());
                    }
                }
                if !missing_refs.is_empty() {
                    let mut e = refusal(
                        NOT_FOUND,
                        REFUSALS.render(
                            "copy_missing_refs",
                            &[
                                ("rid", &rid.to_string()),
                                ("refs", &py_repr_value(&Value::Array(missing_refs))),
                            ],
                        ),
                    );
                    with(&mut e, "arg", json!("ids"));
                    return Err(e);
                }
            }
            let n = rows.len();
            db.insert(&to, &rows).map_err(db_err)?;
            // the images the rows name go with them: the bytes are kept per owner
            for image in rows.iter().flat_map(image_refs) {
                db.0.execute(
                    "INSERT OR REPLACE INTO blobs (owner, ref, media_type, data)
                     SELECT ?1, ref, media_type, data FROM blobs WHERE owner = ?2 AND ref = ?3",
                    params![to, from, image],
                )
                .map_err(db_err)?;
            }
            Ok(json!({"ids": ids, "copied": n}))
        })
        .await
    }

    async fn inject(&self, id: &AgentId, a: verbs::Inject, kernel: &Arc<Kernel>) -> Value {
        let staged = match stage_tables(&a.tables) {
            Ok(s) => s,
            Err(e) => return e,
        };
        self.tx(id, kernel, move |db| {
            // Every row and fold is replaced, in this one transaction. The raw bytes stay: a
            // dump never shows them, so the tables say nothing of them.
            db.0.execute_batch(STORE_TEXTS.text("wipe_tables"))
                .map_err(db_err)?;
            let mut rows = 0usize;
            for (owner, rs) in &staged.rows {
                db.insert(owner, rs).map_err(db_err)?;
                rows += rs.len();
            }
            for (owner, fold, members) in &staged.fold_refs {
                db.set_refs(owner, *fold, members).map_err(db_err)?;
            }
            Ok(json!({"rows": rows}))
        })
        .await
    }

    async fn put_bytes(
        &self,
        id: &AgentId,
        a: verbs::PutBytes,
        body: Option<&Blob>,
        kernel: &Arc<Kernel>,
    ) -> Value {
        let (owner, who) = match caller(kernel) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let key = a.ref_name.clone();
        let media = a.media_type.clone();
        let Some(bytes) = body_at(body, "data").map(<[u8]>::to_vec) else {
            return missing("put_bytes", REFUSALS.text("put_bytes_data"));
        };
        let k = Arc::clone(kernel);
        self.tx(id, kernel, move |db| {
            may_write(&k, &who)?;
            db.0.execute(
                "INSERT OR REPLACE INTO blobs (owner, ref, media_type, data) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![owner, key, media, bytes],
            )
            .map_err(db_err)?;
            Ok(json!({"ref": key, "media_type": media, "bytes": bytes.len()}))
        })
        .await
    }

    async fn get_bytes(
        &self,
        id: &AgentId,
        a: verbs::GetBytes,
        kernel: &Arc<Kernel>,
    ) -> (Value, Option<Blob>) {
        let (owner, _) = match caller(kernel) {
            Ok(o) => o,
            Err(r) => return (r, None),
        };
        let key = a.ref_name.clone();
        let found: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
        let stash = Arc::clone(&found);
        let out = self
            .reading(id, kernel, move |db, _| {
                let row =
                    db.0.query_row(
                        "SELECT media_type, data FROM blobs WHERE owner = ?1 AND ref = ?2",
                        rusqlite::params![owner, key],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                    )
                    .optional()
                    .map_err(db_err)?;
                match row {
                    Some((media, bytes)) => {
                        let head = json!({"ref": key, "media_type": media, "bytes": bytes.len()});
                        *stash.lock().expect("bytes poisoned") = Some(bytes);
                        Ok(head)
                    }
                    None => {
                        let mut r = refusal(
                            NOT_FOUND,
                            REFUSALS.render("get_bytes_none", &[("key", &key)]),
                        );
                        with(&mut r, "ref", Value::from(key.clone()));
                        Err(r)
                    }
                }
            })
            .await;
        let bytes = found.lock().expect("bytes poisoned").take();
        (out, bytes.map(|b| Blob::key("data", b)))
    }

    async fn dump(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Value {
        self.reading(id, kernel, |db, _| {
            Ok(json!({"tables": db.dump().map_err(db_err)?}))
        })
        .await
    }
}

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

#[async_trait]
impl Handler for SqliteStoreBundle {
    type Call = verbs::Call;

    /// The CATALOG name — the entry-point name, not the handler module
    /// (the kind `reflect bundles=all` lists and a system prompt names).
    fn name(&self) -> &str {
        "sqlite_store"
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The allowlist drawn as (file, size) rows (`store_renderer.js`).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// Rows, folds and a search box, drawn in a terminal (`store_ratatui.json`).
    fn ratatui(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RATATUI.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::Call;
        let out = match call {
            Call::Reflect(_) => self.reflect(agent_id, kernel).await,
            // Opens the file (the schema ensured): a bad `path` fails LOUD here,
            // at boot, not on the first pass.
            Call::Boot(_) => {
                let (id, k) = (agent_id.clone(), Arc::clone(kernel));
                let opened = blocking(move || match SqliteStoreBundle.store(&id, &k) {
                    Ok(_) => Value::Null,
                    Err(e) => e,
                })
                .await;
                if opened.is_null() {
                    return Ok(None);
                }
                opened
            }
            Call::Append(a) => {
                let out = self.append(agent_id, a, kernel).await;
                // one `appended` event per new row; a refusal has no `ids`
                for id in out
                    .get("ids")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    kernel
                        .emit(
                            agent_id,
                            json!({"type": "appended", "table": "rows", "id": id}),
                        )
                        .await;
                }
                out
            }
            // one `appended` event per copied row, as `append` publishes
            Call::CopyRows(a) => {
                let out = self.copy(agent_id, a, kernel).await;
                for id in out
                    .get("ids")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    kernel
                        .emit(
                            agent_id,
                            json!({"type": "appended", "table": "rows", "id": id}),
                        )
                        .await;
                }
                out
            }
            Call::Read(a) => self.read(agent_id, a, kernel).await,
            Call::Search(a) => self.search(agent_id, a, kernel).await,
            // WHAT CHANGED, PUBLISHED on the store's own inbox, as `appended` is: a prune that
            // removed rows (`pruned {n}`) and a whole-store inject (`injected {rows}`) — the
            // file shrank or was replaced; its view re-reads the sizes on these
            Call::Prune(a) => {
                let out = self.prune(agent_id, a, kernel).await;
                if let Some(n) = out.get("pruned").and_then(Value::as_u64).filter(|n| *n > 0) {
                    kernel
                        .emit(agent_id, json!({"type": "pruned", "n": n}))
                        .await;
                }
                out
            }
            Call::Inject(a) => {
                let out = self.inject(agent_id, a, kernel).await;
                if let Some(rows) = out
                    .get("rows")
                    .filter(|_| out.get("error").is_none())
                    .cloned()
                {
                    kernel
                        .emit(agent_id, json!({"type": "injected", "rows": rows}))
                        .await;
                }
                out
            }
            Call::Dump(_) => self.dump(agent_id, kernel).await,
            Call::Query(a) => self.query(agent_id, a, kernel).await,
            // the bytes verbs ride the binary path only (`handle_binary`)
            Call::PutBytes(_) => refusal(BAD_ARG, REFUSALS.text("put_bytes_binary")),
            Call::GetBytes(_) => refusal(BAD_ARG, REFUSALS.text("get_bytes_binary")),
        };
        Ok(Some(out))
    }

    /// `put_bytes` takes the raw bytes as the body at `data`, `get_bytes` answers
    /// them as the reply body there; every other verb is `handle`'s.
    async fn handle_binary(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        body: Option<Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<Blob>), BundleError> {
        match call {
            verbs::Call::PutBytes(a) => {
                let out = self.put_bytes(agent_id, a, body.as_ref(), kernel).await;
                // published as the other writes are: `bytes_put {ref}`
                if out.get("error").is_none() {
                    kernel
                        .emit(agent_id, json!({"type": "bytes_put", "ref": out["ref"]}))
                        .await;
                }
                Ok((Some(out), None))
            }
            verbs::Call::GetBytes(a) => {
                let (out, blob) = self.get_bytes(agent_id, a, kernel).await;
                Ok((Some(out), blob))
            }
            other => Ok((self.handle(agent_id, other, kernel).await?, None)),
        }
    }

    /// A deleted store agent DELETES ITS DATA — the file and its WAL/SHM
    /// siblings — as ram_store's tables die with the agent (owner decision,
    /// 2026-09-26). Only an explicit `delete_agent` reaches here: the stop's
    /// teardown walk calls [`Self::on_shutdown`], which keeps the file.
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        let open = conns(kernel)
            .0
            .lock()
            .expect("sqlite_store poisoned")
            .remove(&agent_id.0);
        let keep = fantastic_kernel::lifecycle::keep_memory(kernel, agent_id);
        let (id, k) = (agent_id.clone(), Arc::clone(kernel));
        // the last holder of the store closes its file, which writes to it
        let gone = tokio::task::spawn_blocking(move || {
            drop(open);
            if keep {
                return Ok(());
            }
            let path = resolve_path(&record(&k, &id), &k, &own_root(&k, &id))?;
            for suffix in ["", "-wal", "-shm"] {
                let f = PathBuf::from(format!("{}{suffix}", path.display()));
                match std::fs::remove_file(&f) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("sqlite_store: {}: {e}", f.display())),
                }
            }
            Ok(())
        });
        Ok(gone.await.map_err(|e| e.to_string())??)
    }

    /// NOT a close before the final flush, and never a delete: a teardown walk
    /// must not lose the kernel's last rows. The host closes the file after the
    /// flush ([`close_all`]).
    async fn on_shutdown(
        &self,
        _agent_id: &AgentId,
        _kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// The store's SQL and its few messages (`res/store.txt`), by key: code names the key, the file holds the text.
static STORE_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/store.txt"));

/// This crate's refusal texts, by key (#760): code names the key, the file holds the text.
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
