//! `tail` / `grep` — a job's output SO FAR. A pipe job's
//! stdout and stderr land in `status` only when it ends; while it runs, a caller
//! reads the live line ring: the last lines, or the lines matching a regex, each
//! `{n, stream, line}` (a `grep` hit: `{line, stream, text}`, the matched text and
//! its line number). A PTY job's one stream is its ring, split into lines.

use crate::jobs::{self, Job};
use crate::{JobRef, Stream};
use fancy_regex::Regex;
use fantastic_bundle::{py_splitlines, quote_str};
use fantastic_kernel::refusal::bad;
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

/// A pipe job's live line ring, in bytes — the same bound as the PTY ring.
pub const LINE_RING: usize = 256 * 1024;

/// Append one printed line to a pipe job's ring, dropping the oldest past
/// [`LINE_RING`]. A long line that gives way to little else keeps its end: dropping it
/// whole would empty the ring.
pub fn line_ring_add(job: &mut Job, n: u64, stream: &str, line: &str) {
    job.line_ring
        .push_back((n, stream.to_string(), line.to_string()));
    job.line_ring_bytes += line.len() + 1;
    while job.line_ring_bytes > LINE_RING {
        let Some((_, _, old)) = job.line_ring.front_mut() else {
            break;
        };
        job.line_ring_bytes -= old.len() + 1;
        if job.line_ring_bytes < LINE_RING / 2 {
            *old = keep_end(old, 0);
            job.line_ring_bytes += old.len() + 1;
        } else {
            job.line_ring.pop_front();
            job.line_ring_dropped += 1;
        }
    }
}

/// A printed line as the job keeps it: whole when the ring can hold it, else its end,
/// saying how much was cut. `lost`: the bytes of its start the read already let go.
pub fn cut_line(line: String, lost: usize) -> String {
    if lost == 0 && line.len() < LINE_RING {
        return line;
    }
    keep_end(&line, lost)
}

/// The end of a long `line`, half the ring at most with its mark, so the lines beside
/// it keep the other half.
fn keep_end(line: &str, lost: usize) -> String {
    let mark = |n: usize| {
        let said = crate::REFUSALS.render("line_cut", &[("bytes", &n.to_string())]);
        said + " "
    };
    let mut at = line.len().saturating_sub(LINE_RING / 2) + mark(lost + line.len()).len();
    while !line.is_char_boundary(at) {
        at += 1;
    }
    mark(lost + at) + &line[at..]
}

/// The output a job has printed so far, oldest first, and how many earlier lines
/// the ring already dropped.
fn job_lines(job: &Job, stream: &str) -> (Vec<(u64, String, String)>, u64) {
    if let Some(pty) = &job.pty {
        let (text, dropped) = pty.ring_text();
        let rows = py_splitlines(&text)
            .into_iter()
            .enumerate()
            .map(|(i, l)| (dropped + i as u64 + 1, "pty".to_string(), l.to_string()))
            .collect();
        return (rows, dropped);
    }
    let rows = job
        .line_ring
        .iter()
        .filter(|(_, s, _)| stream == "both" || s == stream)
        .cloned()
        .collect();
    (rows, job.line_ring_dropped)
}

fn row(r: &(u64, String, String)) -> Value {
    json!({"n": r.0, "stream": r.1, "line": r.2})
}

/// A `grep` hit (#816): the matched `text` and its source, the `line` (the job's line
/// number) and the `stream` it was printed on — the shape every `grep` hit has.
fn hit(r: &(u64, String, String)) -> Value {
    json!({"line": r.0, "stream": r.1, "text": r.2})
}

/// `tail {job_id, lines, stream}` — the last lines a job has printed so far.
///
/// The reply's `dropped` counts every printed line it does NOT carry (#1291): the
/// lines the ring already lost AND the earlier lines its `lines` count left out. A
/// job that printed 250 lines, read with the last 200, says `dropped` 50; a reader
/// whose first line is not the job's first can tell its head was cut, and by how much.
pub fn tail_reply(
    kernel: &Kernel,
    owner: &AgentId,
    jid: &JobRef,
    lines: u64,
    stream: Stream,
) -> Value {
    let n = lines as usize;
    let stream = stream.as_str();
    let table = jobs::jobs(kernel);
    let g = table.lock();
    let Some(job) = jid.find(&g, owner) else {
        return crate::no_such_job(jid);
    };
    let (rows, ring_dropped) = job_lines(job, stream);
    let printed = if job.pty.is_some() {
        ring_dropped + rows.len() as u64
    } else {
        job.lines
    };
    let cut = rows.len().saturating_sub(n);
    let shown = jid.id.0;
    json!({
        "job_id": jid.id.0,
        "status": job.status,
        "lines": rows[cut..].iter().map(row).collect::<Vec<_>>(),
        "printed": printed,
        "dropped": ring_dropped + cut as u64,
        "origin": crate::REFUSALS.render(
            "tail_origin",
            &[("owner", &owner.to_string()), ("shown", &shown.to_string())],
        ),
    })
}

/// `grep {job_id, match, lines?, stream?}` — the lines printed so far matching a
/// regex (the last `lines` of them).
pub fn grep_reply(
    kernel: &Kernel,
    owner: &AgentId,
    job_id: i64,
    pattern: &str,
    lines: u64,
    stream: Stream,
) -> Value {
    let jid = JobRef::of(job_id);
    let pat = pattern.to_string();
    let rx = match Regex::new(&pat) {
        Ok(r) => r,
        Err(e) => {
            return bad(
                "grep",
                "match",
                &crate::REFUSALS.render("valid_regex", &[("e", &e.to_string())]),
            )
        }
    };
    let n = lines as usize;
    let stream = stream.as_str();
    let table = jobs::jobs(kernel);
    let g = table.lock();
    let Some(job) = jid.find(&g, owner) else {
        return crate::no_such_job(&jid);
    };
    let (rows, dropped) = job_lines(job, stream);
    let hits: Vec<&(u64, String, String)> = rows
        .iter()
        .filter(|r| rx.is_match(&r.2).unwrap_or(false))
        .collect();
    let shown = jid.id.0;
    json!({
        "job_id": jid.id.0,
        "status": job.status,
        "matches": hits[hits.len().saturating_sub(n)..].iter().map(|r| hit(r)).collect::<Vec<_>>(),
        "total": hits.len(),
        "scanned": rows.len(),
        "dropped": dropped,
        "origin": crate::REFUSALS.render(
            "grep_origin",
            &[
                ("owner", &owner.to_string()),
                ("shown", &shown.to_string()),
                ("pattern", &quote_str(&pat)),
            ],
        ),
    })
}
