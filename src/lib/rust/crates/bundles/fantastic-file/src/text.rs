//! The text verbs — the editing organ: read, write,
//! edit, append, undo.
//!
//! A text document is edited HERE, with the caller's OWN grants on this bridge.
//! Every byte goes through [`fantastic_fs`] under this bridge's clamp, `allow` list
//! and `readonly`; a commit is [`fantastic_fs::write_bytes`] (tmp sibling + atomic
//! replace), the tmp judged by the TARGET path's exposure.

use crate::{allow_list, clamped, gate_path, norm, readonly_refusal, verbs};
use fantastic_bundle::quote_str;
use fantastic_kernel::refusal as rf;
use fantastic_kernel::{body_at, Blob};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Lines per `read` page when the caller names no `limit`.
pub(crate) const READ_LIMIT: u64 = 200;

type Key = (String, String);
type LockMap = Mutex<HashMap<Key, Arc<tokio::sync::Mutex<()>>>>;

/// The text verbs' RAM state, one per registered [`crate::FileBundle::default()`] (so per
/// kernel): the undo slots and the per-document locks.
#[derive(Default)]
pub(crate) struct TextState {
    /// ONE undo slot per (bridge, path): the bytes the last `write`/`edit`/
    /// `append` replaced (`None` = the file did not exist). `undo` swaps file ↔
    /// slot, so a second `undo` is redo. RAM only — nothing on disk, lost on
    /// restart.
    /// TODO: memory leak possible — one slot per edited path, unbounded paths × size.
    undo: Mutex<HashMap<Key, Option<Vec<u8>>>>,
    locks: LockMap,
}

impl TextState {
    fn slots(&self) -> MutexGuard<'_, HashMap<Key, Option<Vec<u8>>>> {
        self.undo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bridge is going away — its undo slots go with it.
    pub(crate) fn drop_slots(&self, bridge: &str) {
        self.slots().retain(|(b, _), _| b != bridge);
    }

    // ─── per-document serialization ─────────────────────────────────
    // A mutate is read → verify → commit; two concurrent mutates on ONE document
    // interleaved there would both derive from the same pre-image and the second
    // commit would silently discard the first. One lock per (bridge, path), held from
    // the first read through the commit; `if_match` is checked UNDER it. A multi-file
    // edit takes its locks in sorted order so overlapping transactions cannot
    // deadlock. Entries are pruned once nobody but the map holds them.

    async fn hold(self: &Arc<Self>, bridge: &str, paths: &[String]) -> Held {
        let mut keys: Vec<Key> = paths
            .iter()
            .map(|p| (bridge.to_string(), p.clone()))
            .collect();
        keys.sort();
        keys.dedup();
        let arcs: Vec<Arc<tokio::sync::Mutex<()>>> = {
            let mut m = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
            keys.iter()
                .map(|k| Arc::clone(m.entry(k.clone()).or_default()))
                .collect()
        };
        let mut guards = Vec::with_capacity(arcs.len());
        for a in arcs {
            guards.push(a.lock_owned().await);
        }
        Held {
            state: Arc::clone(self),
            keys,
            guards,
        }
    }
}

/// The held document locks — released (and pruned) on drop.
struct Held {
    state: Arc<TextState>,
    keys: Vec<Key>,
    guards: Vec<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.guards.clear();
        let mut m = self
            .state
            .locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for k in &self.keys {
            if m.get(k).is_some_and(|a| Arc::strong_count(a) == 1) {
                m.remove(k);
            }
        }
    }
}

/// The on-demand version: a content hash, computed, never stored.
pub(crate) fn version_of(data: &[u8]) -> String {
    version_hex(&Sha256::digest(data))
}

/// A version from the SHA-256 of a document.
fn version_hex(d: &[u8]) -> String {
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    let mut v = hex[..16].to_string();
    // A version that parses as a number would arrive as one and lose its digits;
    // hex never starts with a non-digit number form, so 'a' breaks the parse.
    if v.parse::<f64>().is_ok() {
        v.replace_range(0..1, "a");
    }
    v
}

/// The lock / slot key of a path — its normalized form.
fn key_of(path: &str) -> String {
    norm(path).unwrap_or_else(|| path.to_string())
}

/// The document this call carries. On the BINARY channel the blob
/// IS the `bytes` argument (present even when empty); on the text channel a str
/// `bytes` is utf-8-encoded (a spawned program's ctrl-fd wire is JSON and has no
/// bytes type). Anything else is `missing`.
fn doc(verb: &str, bytes: Option<&str>, blob: Option<&[u8]>, what: &str) -> Result<Vec<u8>, Value> {
    if let Some(b) = blob {
        return Ok(b.to_vec());
    }
    match bytes {
        Some(s) => Ok(s.as_bytes().to_vec()),
        None => {
            // the prose says what the body is; `arg` names the field, as a machine reads it
            let mut r = rf::missing(
                verb,
                &crate::REFUSALS.render("bytes_missing", &[("what", what)]),
            );
            rf::with(&mut r, "arg", json!("bytes"));
            Err(r)
        }
    }
}

/// The document's bytes, or `None` when no file is there.
fn current(root: &Path, path: &str) -> Result<Option<Vec<u8>>, String> {
    if fantastic_fs::is_file(root, path)? {
        fantastic_fs::read_bytes(root, path).map(Some)
    } else {
        Ok(None)
    }
}

/// The on-demand optimistic guard: a refusal when `if_match` names another
/// version (an absent document has no version and never matches). `expected`
/// echoes the caller's value.
fn mismatch(path: &str, want: &str, have_bytes: Option<&[u8]>) -> Option<Value> {
    let have = have_bytes.map(version_of);
    if have.as_deref() == Some(want) {
        return None;
    }
    Some(json!({
        "error": crate::REFUSALS.text("version_mismatch"),
        "reason": "version_mismatch",
        "path": path,
        "expected": want,
        "actual": have,
    }))
}

/// The gate: readonly for a mutate, a real path, the clamp and the
/// allow list on both ends. `Ok(root)` or the refusal.
fn text_gate<'a>(
    verb: &str,
    root: &'a Result<PathBuf, String>,
    meta: &Map<String, Value>,
    path: &str,
    mutate: bool,
    readonly: bool,
) -> Result<&'a Path, Value> {
    if mutate && readonly {
        return Err(readonly_refusal());
    }
    if let Some(err) = gate_path(verb, "path", root, &allow_list(meta), path) {
        return Err(err);
    }
    clamped(root)
}

fn transport(e: String) -> Value {
    rf::refusal(rf::TRANSPORT_ERROR, e)
}

fn not_found(root: &std::path::Path, path: &str) -> Value {
    let hint = fantastic_fs::not_found_hint(root, path);
    let mut v = rf::refusal(
        rf::NOT_FOUND,
        crate::REFUSALS.render(
            "file_not_found",
            &[("path", &quote_str(path)), ("hint", &hint)],
        ),
    );
    rf::with(&mut v, "path", json!(path));
    v
}

/// The documents a verb writes: what it locks before it reads.
fn written(call: &verbs::Call) -> Vec<String> {
    use verbs::Call;
    match call {
        Call::Write(a) => vec![key_of(a.path.as_deref().unwrap_or_default())],
        Call::Append(a) => vec![key_of(&a.path)],
        Call::Edit(a) => a.edits.iter().map(|e| key_of(&e.path)).collect(),
        Call::Undo(a) => vec![key_of(&a.path)],
        _ => Vec::new(),
    }
}

/// One text verb of the bridge `at`. `body` is the binary channel's (`None` on the text
/// channel). The document's lock is taken here, without a thread; the work on the disk runs
/// off the agents' threads and holds the lock to its end.
pub(crate) async fn dispatch(
    st: &Arc<TextState>,
    at: crate::At,
    call: verbs::Call,
    body: Option<Blob>,
) -> Value {
    let held = st.hold(&at.id.0, &written(&call)).await;
    let st = Arc::clone(st);
    fantastic_fs::off(move || {
        let _held = held;
        let blob = body_at(body.as_ref(), "bytes");
        run(
            &st,
            &at.id.0,
            &at.meta,
            &at.root(),
            &call,
            blob,
            at.readonly,
        )
    })
    .await
}

/// [`dispatch`]'s work, its documents locked by the caller.
fn run(
    st: &TextState,
    bridge: &str,
    meta: &Map<String, Value>,
    root: &Result<PathBuf, String>,
    call: &verbs::Call,
    blob: Option<&[u8]>,
    readonly: bool,
) -> Value {
    use verbs::Call;
    match call {
        Call::Read(a) => read(bridge, meta, root, a),
        Call::Write(a) => write(st, bridge, meta, root, a, blob, readonly),
        Call::Append(a) => append(st, bridge, meta, root, a, blob, readonly),
        Call::Edit(a) => edit(st, bridge, meta, root, a, blob, readonly),
        Call::Undo(a) => undo(st, bridge, meta, root, a, readonly),
        _ => unreachable!("only the text verbs are dispatched here"),
    }
}

fn read(
    bridge: &str,
    meta: &Map<String, Value>,
    root: &Result<PathBuf, String>,
    a: &verbs::Read,
) -> Value {
    let path = a.path.as_deref().unwrap_or_default();
    let off = a.offset as usize;
    let limit = a.limit as usize;
    let root = match text_gate("read", root, meta, path, false, false) {
        Ok(r) => r,
        Err(e) => return e,
    };
    match fantastic_fs::is_file(root, path) {
        Ok(true) => {}
        Ok(false) => return not_found(root, path),
        Err(e) => return transport(e),
    }
    // read a piece at a time: only the page's lines are held, whatever the file's size
    let mut scan = Scan::new(off, off.saturating_add(limit));
    if let Err(e) = fantastic_fs::read_pieces(root, path, |piece| scan.take(piece)) {
        return transport(e);
    }
    if scan.nul {
        return rf::bad("read", "path", crate::REFUSALS.text("binary_file"));
    }
    if !scan.utf8.whole() {
        return rf::bad("read", "path", crate::REFUSALS.text("not_utf8_file"));
    }
    let (total, newline) = (scan.total(), scan.newline);
    let ver = version_hex(&scan.hash.clone().finalize());
    let page: Vec<Value> = scan
        .page()
        .iter()
        .enumerate()
        .map(|(i, t)| json!({"n": off + i + 1, "text": String::from_utf8_lossy(t)}))
        .collect();
    // HOW TO GET THIS BODY AGAIN — one line; a reader that keeps no body keeps this.
    let origin = crate::REFUSALS.render(
        "read_origin",
        &[
            ("bridge", &bridge.to_string()),
            ("path", &path.to_string()),
            ("from", &(off + 1).to_string()),
            ("to", &(off + page.len()).to_string()),
            ("ver", &ver.to_string()),
            ("off", &off.to_string()),
            ("limit", &limit.to_string()),
        ],
    );
    json!({
        "path": path,
        "lines": page,
        "total": total,
        "eof": off.saturating_add(limit) >= total,
        // whether the file ends in a newline: a whole-document save keeps it as it was
        "newline": newline,
        "version": ver,
        "origin": origin,
    })
}

/// One `read` of a file, a piece at a time: its version, whether it is text, how many
/// lines it has, and the lines of the page `off..end` only.
struct Scan {
    off: usize,
    end: usize,
    hash: Sha256,
    /// A NUL byte was seen: the file is binary, and nothing more of it is read.
    nul: bool,
    utf8: Utf8,
    /// The index of the line being read.
    line: usize,
    /// The line being read holds bytes (a last line with no newline counts).
    open: bool,
    /// The file's last byte so far is a newline.
    newline: bool,
    /// The page's finished lines, and its line being read.
    lines: Vec<Vec<u8>>,
    cur: Vec<u8>,
}

impl Scan {
    fn new(off: usize, end: usize) -> Self {
        Self {
            off,
            end,
            hash: Sha256::new(),
            nul: false,
            utf8: Utf8::default(),
            line: 0,
            open: false,
            newline: false,
            lines: Vec::new(),
            cur: Vec::new(),
        }
    }

    /// The next piece of the file; `false` when no more of it is needed.
    fn take(&mut self, piece: &[u8]) -> bool {
        if piece.contains(&0u8) {
            self.nul = true;
            (self.lines, self.cur) = (Vec::new(), Vec::new());
            return false;
        }
        self.hash.update(piece);
        self.utf8.take(piece);
        // a file that is not text is refused: none of its lines is kept
        let text = !self.utf8.bad;
        if !text {
            (self.lines, self.cur) = (Vec::new(), Vec::new());
        }
        let mut rest = piece;
        while !rest.is_empty() {
            let inside = text && self.line >= self.off && self.line < self.end;
            match rest.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    if inside {
                        self.cur.extend_from_slice(&rest[..i]);
                        self.lines.push(std::mem::take(&mut self.cur));
                    }
                    self.line += 1;
                    self.open = false;
                    rest = &rest[i + 1..];
                }
                None => {
                    if inside {
                        self.cur.extend_from_slice(rest);
                    }
                    self.open = true;
                    rest = &[];
                }
            }
        }
        self.newline = piece.last() == Some(&b'\n');
        true
    }

    /// How many lines the file has: a trailing newline opens no line.
    fn total(&self) -> usize {
        self.line + usize::from(self.open)
    }

    /// The page's lines, the last one of the file with no newline included.
    fn page(mut self) -> Vec<Vec<u8>> {
        if self.open && self.line >= self.off && self.line < self.end {
            self.lines.push(std::mem::take(&mut self.cur));
        }
        self.lines
    }
}

/// Whether the pieces of a file are UTF-8 as a whole: a character may be cut between
/// two pieces.
#[derive(Default)]
struct Utf8 {
    /// The start of a character the last piece cut.
    cut: [u8; 4],
    len: usize,
    bad: bool,
}

impl Utf8 {
    fn take(&mut self, mut piece: &[u8]) {
        while !self.bad && self.len > 0 && !piece.is_empty() {
            self.cut[self.len] = piece[0];
            self.len += 1;
            piece = &piece[1..];
            match std::str::from_utf8(&self.cut[..self.len]) {
                Ok(_) => self.len = 0,
                Err(e) if e.error_len().is_some() || self.len == self.cut.len() => self.bad = true,
                Err(_) => {}
            }
        }
        if self.bad {
            return;
        }
        if let Err(e) = std::str::from_utf8(piece) {
            let rest = &piece[e.valid_up_to()..];
            if e.error_len().is_some() || rest.len() >= self.cut.len() {
                self.bad = true;
            } else {
                self.cut[..rest.len()].copy_from_slice(rest);
                self.len = rest.len();
            }
        }
    }

    /// Every piece was UTF-8 and the last one ended on a whole character.
    fn whole(&self) -> bool {
        !self.bad && self.len == 0
    }
}

fn write(
    st: &TextState,
    bridge: &str,
    meta: &Map<String, Value>,
    root: &Result<PathBuf, String>,
    a: &verbs::Write,
    blob: Option<&[u8]>,
    readonly: bool,
) -> Value {
    let path = a.path.as_deref().unwrap_or_default();
    let root = match text_gate("write", root, meta, path, true, readonly) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let data = match doc(
        "write",
        a.bytes.as_deref(),
        blob,
        crate::REFUSALS.text("doc_whole"),
    ) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let key = key_of(path);
    let before = match current(root, path) {
        Ok(b) => b,
        Err(e) => return transport(e),
    };
    if let Some(want) = a.if_match.as_deref() {
        if let Some(err) = mismatch(path, want, before.as_deref()) {
            return err;
        }
    }
    if let Err(e) = fantastic_fs::write_bytes(root, path, &data, true, None) {
        return transport(e);
    }
    st.slots().insert((bridge.to_string(), key), before);
    json!({"path": path, "size": data.len(), "version": version_of(&data)})
}

fn append(
    st: &TextState,
    bridge: &str,
    meta: &Map<String, Value>,
    root: &Result<PathBuf, String>,
    a: &verbs::Append,
    blob: Option<&[u8]>,
    readonly: bool,
) -> Value {
    let path = a.path.as_str();
    let root = match text_gate("append", root, meta, path, true, readonly) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let data = match doc(
        "append",
        a.bytes.as_deref(),
        blob,
        crate::REFUSALS.text("doc_chunk"),
    ) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let key = key_of(path);
    let before = match current(root, path) {
        Ok(b) => b,
        Err(e) => return transport(e),
    };
    let size = match fantastic_fs::write_chunk(root, path, &data, None, false) {
        Ok((_, size)) => size,
        Err(e) => return transport(e),
    };
    let whole = match fantastic_fs::read_bytes(root, path) {
        Ok(w) => w,
        Err(e) => return transport(e),
    };
    st.slots().insert((bridge.to_string(), key), before);
    json!({"path": path, "size": size, "version": version_of(&whole)})
}

/// SEARCH/REPLACE blocks → `(file, search, replace)` triples, taken VERBATIM (the
/// marker lines excluded). A block may name its file on its opening line
/// (`<<<<<<< SEARCH path/to/file`); then `file` is `Some`, otherwise `None`.
/// A block is fenced by N `<` (N ≥ 7; use 8 when the text holds conflict
/// markers): its divider is exactly N `=` and its close exactly N `>` + ` REPLACE`.
/// `replace` is `None` when the block has no new lines at all, `Some("")` for one empty line.
/// `Err` on a block that opens but does not close.
fn parse_hunks(text: &str) -> Result<Vec<(Option<String>, String, Option<String>)>, String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut hunks: Vec<(Option<String>, String, Option<String>)> = Vec::new();
    let n = lines.len();
    let mut i = 0;
    while i < n {
        let Some((width, file)) = fence_open(lines[i]) else {
            i += 1;
            continue;
        };
        let divider = "=".repeat(width);
        let close = format!("{} REPLACE", ">".repeat(width));
        let mut j = i + 1;
        let mut search: Vec<&str> = Vec::new();
        while j < n && lines[j] != divider.as_str() {
            search.push(lines[j]);
            j += 1;
        }
        if j >= n {
            return Err(crate::REFUSALS.render("no_divider", &[("divider", &divider)]));
        }
        j += 1;
        let mut replace: Vec<&str> = Vec::new();
        while j < n && lines[j] != close.as_str() {
            if lines[j] == divider.as_str() {
                return Err(crate::REFUSALS.render("second_divider", &[("divider", &divider)]));
            }
            replace.push(lines[j]);
            j += 1;
        }
        if j >= n {
            return Err(crate::REFUSALS.render("no_close", &[("close", &close)]));
        }
        let new = (!replace.is_empty()).then(|| replace.join("\n"));
        hunks.push((file, search.join("\n"), new));
        i = j + 1;
    }
    Ok(hunks)
}

/// An opener: N `<` (N ≥ 7), then ` SEARCH`, then optionally ` <path>`.
/// Returns the fence width N and the named file, if any.
fn fence_open(line: &str) -> Option<(usize, Option<String>)> {
    let width = line.bytes().take_while(|b| *b == b'<').count();
    if width < 7 {
        return None;
    }
    let rest = line[width..].strip_prefix(" SEARCH")?;
    if rest.is_empty() {
        return Some((width, None));
    }
    let path = rest.strip_prefix(' ')?.trim();
    Some((width, (!path.is_empty()).then(|| path.to_string())))
}

/// Count non-overlapping hits; an empty needle counts code points + 1,
/// so `hits != 1` still fails loud.
fn count_occurrences(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return haystack.chars().count() + 1;
    }
    haystack.matches(needle).count()
}

/// `text` without the one place `old` matches. Whole lines go with their line break: the one
/// after them, or, at the end of the text, the one before.
fn delete_lines(text: &str, old: &str) -> String {
    let Some((before, after)) = text.split_once(old) else {
        return text.to_string();
    };
    let whole = before.is_empty() || before.ends_with('\n');
    let next = after.strip_prefix("\r\n").or(after.strip_prefix('\n'));
    let (before, after) = match next {
        Some(rest) if whole => (before, rest),
        // the last line, its own line break not in the match
        None if whole && after.is_empty() && !old.ends_with('\n') => {
            let kept = before.strip_suffix('\n').unwrap_or(before);
            (kept.strip_suffix('\r').unwrap_or(kept), after)
        }
        _ => (before, after),
    };
    format!("{before}{after}")
}

/// One file of an edit transaction.
struct Edit {
    path: String,
    hunks: Vec<(String, Option<String>)>,
    if_match: Option<String>,
    before: Vec<u8>,
    new: Vec<u8>,
}

fn edit(
    st: &TextState,
    bridge: &str,
    meta: &Map<String, Value>,
    root: &Result<PathBuf, String>,
    a: &verbs::Edit,
    blob: Option<&[u8]>,
    readonly: bool,
) -> Value {
    if readonly {
        return readonly_refusal();
    }
    let edits = &a.edits;
    let data = match doc(
        "edit",
        a.bytes.as_deref(),
        blob,
        crate::REFUSALS.text("doc_patch"),
    ) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let Ok(text) = std::str::from_utf8(&data) else {
        return rf::bad("edit", "bytes", crate::REFUSALS.text("patch_not_utf8"));
    };
    let hunks = match parse_hunks(text) {
        Ok(h) => h,
        Err(e) => {
            return rf::bad(
                "edit",
                "bytes",
                &crate::REFUSALS.render("patch_malformed", &[("e", &e.to_string())]),
            )
        }
    };
    if hunks.is_empty() {
        return rf::bad("edit", "bytes", crate::REFUSALS.text("needs_block"));
    }
    let allow = allow_list(meta);
    // #206 — a block may name its file on its opening line. Either every block
    // names one or none does; named blocks are matched to `edits` by path, so the
    // per-edit `hunks` counts are not needed.
    let named = hunks.iter().any(|(f, _, _)| f.is_some());
    if named {
        if hunks.iter().any(|(f, _, _)| f.is_none()) {
            return rf::bad("edit", "bytes", crate::REFUSALS.text("name_every_block"));
        }
        let known: Vec<Option<String>> = edits.iter().map(|e| norm(&e.path)).collect();
        for (file, _, _) in &hunks {
            let Some(file) = file else { continue };
            if !known.iter().any(|k| *k == norm(file)) {
                return rf::bad(
                    "edit",
                    "bytes",
                    &crate::REFUSALS.render("block_not_in_edits", &[("file", &file.to_string())]),
                );
            }
        }
    }
    let mut plan: Vec<Edit> = Vec::new();
    let mut cursor = 0usize;
    for (i, e) in edits.iter().enumerate() {
        let path = e.path.as_str();
        if plan.iter().any(|p| norm(&p.path) == norm(path)) {
            return rf::bad("edit", "edits", crate::REFUSALS.text("path_once"));
        }
        if let Some(gate) = gate_path("edit", "edits", root, &allow, path) {
            return gate;
        }
        if named {
            let want = norm(path);
            let mine: Vec<(String, Option<String>)> = hunks
                .iter()
                .filter(|(f, _, _)| f.as_deref().and_then(norm) == want)
                .map(|(_, s, r)| (s.clone(), r.clone()))
                .collect();
            if mine.is_empty() {
                return rf::bad(
                    "edit",
                    "edits",
                    &crate::REFUSALS.render(
                        "no_block_names",
                        &[("i", &i.to_string()), ("path", &quote_str(path))],
                    ),
                );
            }
            if let Some(stated) = e.hunks.map(std::num::NonZeroU64::get) {
                if stated != mine.len() as u64 {
                    return rf::bad(
                        "edit",
                        "edits",
                        &crate::REFUSALS.render(
                            "hunks_mismatch",
                            &[
                                ("i", &i.to_string()),
                                ("path", &quote_str(path)),
                                ("stated", &stated.to_string()),
                                ("have", &mine.len().to_string()),
                            ],
                        ),
                    );
                }
            }
            cursor = cursor.saturating_add(mine.len());
            plan.push(Edit {
                path: path.to_string(),
                hunks: mine,
                if_match: e.if_match.clone(),
                before: Vec::new(),
                new: Vec::new(),
            });
            continue;
        }
        // #206 — with exactly one file, `hunks` may be left out: every block of
        // the blob applies to it. With several files the split must be stated.
        let n = if edits.len() == 1 && e.hunks.is_none() {
            hunks.len()
        } else {
            let Some(n) = e.hunks.map(std::num::NonZeroU64::get) else {
                return rf::bad(
                    "edit",
                    "edits",
                    &format!("edit {i} ({}): `hunks` (int >= 1)", quote_str(path)),
                );
            };
            usize::try_from(n).unwrap_or(usize::MAX)
        };
        // The slice `hunks[cursor..cursor + n]` CLAMPS and keeps going,
        // so every edit is validated and `cursor` holds the full claim.
        let lo = cursor.min(hunks.len());
        let hi = cursor.saturating_add(n).min(hunks.len());
        plan.push(Edit {
            path: path.to_string(),
            hunks: hunks[lo..hi]
                .iter()
                .map(|(_, s, r)| (s.clone(), r.clone()))
                .collect(),
            if_match: e.if_match.clone(),
            before: Vec::new(),
            new: Vec::new(),
        });
        cursor = cursor.saturating_add(n);
    }
    if cursor != hunks.len() {
        let hint = if edits.len() == 1 {
            crate::REFUSALS.text("one_file_hint")
        } else {
            ""
        };
        return rf::bad(
            "edit",
            "edits",
            &crate::REFUSALS.render(
                "hunk_sum",
                &[
                    ("cursor", &cursor.to_string()),
                    ("have", &hunks.len().to_string()),
                    ("hint", hint),
                ],
            ),
        );
    }
    let root = match clamped(root) {
        Ok(r) => r,
        Err(e) => return e,
    };
    edit_txn(st, bridge, root, plan, a.dry_run)
}

/// The locked half of `edit`: verify every hunk against the CURRENT document
/// (`if_match` checked here, under the lock), then commit all; a mid-commit
/// failure restores every document already written from its pre-image.
fn edit_txn(
    st: &TextState,
    bridge: &str,
    root: &Path,
    mut plan: Vec<Edit>,
    dry_run: bool,
) -> Value {
    for e in &mut plan {
        let raw = match current(root, &e.path) {
            Ok(Some(r)) => r,
            Ok(None) => return not_found(root, &e.path),
            Err(err) => return transport(err),
        };
        if let Some(want) = e.if_match.as_deref() {
            if let Some(err) = mismatch(&e.path, want, Some(&raw)) {
                return err;
            }
        }
        let Ok(mut working) = String::from_utf8(raw.clone()) else {
            return rf::bad(
                "edit",
                "edits",
                &crate::REFUSALS.render("not_utf8_text", &[("path", &quote_str(&e.path))]),
            );
        };
        for (idx, (search, replace)) in e.hunks.iter().enumerate() {
            let hits = count_occurrences(&working, search);
            if hits != 1 {
                let (reason, detail) = if hits == 0 {
                    (
                        "no_match",
                        crate::REFUSALS.text("search_not_found").to_string(),
                    )
                } else {
                    (
                        "ambiguous",
                        crate::REFUSALS.render("search_ambiguous", &[("hits", &hits.to_string())]),
                    )
                };
                return json!({
                    "error": crate::REFUSALS.text("hunk_failed"),
                    "reason": reason,
                    "failed": [{"path": e.path, "index": idx, "reason": detail}],
                });
            }
            working = match replace {
                Some(new) => working.replacen(search.as_str(), new, 1),
                None => delete_lines(&working, search),
            };
        }
        e.before = raw;
        e.new = working.into_bytes();
    }
    if dry_run {
        return json!({
            "dry_run": true,
            "edits": plan
                .iter()
                .map(|e| json!({"path": e.path, "hunks": e.hunks.len()}))
                .collect::<Vec<_>>(),
        });
    }
    let mut written: Vec<usize> = Vec::new();
    for (i, e) in plan.iter().enumerate() {
        if let Err(err) = fantastic_fs::write_bytes(root, &e.path, &e.new, true, None) {
            // ROLL BACK what already landed — every pre-image is in hand.
            for &w in &written {
                let _ = fantastic_fs::write_bytes(root, &plan[w].path, &plan[w].before, true, None);
            }
            let mut out = transport(err);
            rf::with(
                &mut out,
                "restored",
                json!(written
                    .iter()
                    .map(|&w| plan[w].path.clone())
                    .collect::<Vec<_>>()),
            );
            rf::with(&mut out, "failed_path", json!(e.path));
            return out;
        }
        written.push(i);
    }
    {
        let mut slots = st.slots();
        for e in &plan {
            slots.insert(
                (bridge.to_string(), key_of(&e.path)),
                Some(e.before.clone()),
            );
        }
    }
    json!({
        "edited": true,
        "edits": plan
            .iter()
            .map(|e| json!({
                "path": e.path,
                "hunks": e.hunks.len(),
                "size": e.new.len(),
                "version": version_of(&e.new),
            }))
            .collect::<Vec<_>>(),
    })
}

fn undo(
    st: &TextState,
    bridge: &str,
    meta: &Map<String, Value>,
    root: &Result<PathBuf, String>,
    a: &verbs::Undo,
    readonly: bool,
) -> Value {
    let path = a.path.as_str();
    let root = match text_gate("undo", root, meta, path, true, readonly) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let key = key_of(path);
    let slot_key = (bridge.to_string(), key);
    let Some(slot) = st.slots().get(&slot_key).cloned() else {
        let mut v = rf::refusal_hint(
            rf::NOT_FOUND,
            crate::REFUSALS.render("nothing_to_undo", &[("path", &quote_str(path))]),
            crate::REFUSALS.text("nothing_to_undo_hint"),
        );
        rf::with(&mut v, "path", json!(path));
        return v;
    };
    let now = match current(root, path) {
        Ok(n) => n,
        Err(e) => return transport(e),
    };
    let done = match &slot {
        None => match now {
            Some(_) => fantastic_fs::remove(root, path, false),
            None => Ok(()),
        },
        Some(bytes) => fantastic_fs::write_bytes(root, path, bytes, true, None),
    };
    if let Err(e) = done {
        return transport(e);
    }
    st.slots().insert(slot_key, now);
    match slot {
        None => json!({"undone": true, "path": path, "deleted": true}),
        Some(bytes) => json!({"undone": true, "path": path, "version": version_of(&bytes)}),
    }
}
