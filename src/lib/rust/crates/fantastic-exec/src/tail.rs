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
use std::collections::VecDeque;

/// A pipe job's live line ring, in bytes — the same bound as the PTY ring.
pub const LINE_RING: usize = 256 * 1024;

/// A pipe job's live line ring: every line it printed, as `(n, stream, line)`, the last
/// [`LINE_RING`] bytes of them (each line and its newline). The lines' text is held as
/// one run and each line adds 16 bytes to it, so a job that printed short or empty lines
/// holds little more than the ring's bytes.
#[derive(Default)]
pub struct LineRing {
    /// Each kept line, oldest first.
    lines: VecDeque<Entry>,
    /// The kept lines' text, one after another, with no newline between them.
    text: VecDeque<u8>,
    /// Lines the ring already dropped from its front.
    dropped: u64,
}

/// One kept line: its number, and the length of its text with its stream in the low bit
/// (set: stderr).
struct Entry {
    n: u64,
    len_stream: u64,
}

impl Entry {
    fn new(n: u64, stream: &str, len: usize) -> Self {
        Self {
            n,
            len_stream: ((len as u64) << 1) | u64::from(stream == "stderr"),
        }
    }

    fn len(&self) -> usize {
        (self.len_stream >> 1) as usize
    }

    fn stream(&self) -> &'static str {
        if self.len_stream & 1 == 1 {
            "stderr"
        } else {
            "stdout"
        }
    }
}

impl LineRing {
    /// Bytes held: each line and its newline.
    fn bytes(&self) -> usize {
        self.text.len() + self.lines.len()
    }

    /// Lines the ring already dropped from its front.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Append one printed line, dropping the oldest past [`LINE_RING`]. A long line that
    /// gives way to little else keeps its end: dropping it whole would empty the ring.
    /// Room is made before the line is added, so the ring's buffers never grow past
    /// what the bound lets them hold.
    pub fn add(&mut self, n: u64, stream: &str, line: &str) {
        let add = line.len() + 1;
        while self.bytes() + add > LINE_RING {
            let Some(old) = self.lines.front() else {
                break;
            };
            let len = old.len();
            if self.bytes() + add - (len + 1) < LINE_RING / 2 {
                let whole: Vec<u8> = self.text.drain(..len).collect();
                let end = keep_end(&String::from_utf8_lossy(&whole), 0);
                for b in end.bytes().rev() {
                    self.text.push_front(b);
                }
                if let Some(old) = self.lines.front_mut() {
                    *old = Entry::new(old.n, old.stream(), end.len());
                }
            } else {
                self.text.drain(..len);
                self.lines.pop_front();
                self.dropped += 1;
            }
        }
        self.lines.push_back(Entry::new(n, stream, line.len()));
        self.text.extend(line.as_bytes());
    }

    /// The kept lines of `stream` (`both`: every one), oldest first, as `(n, stream, line)`.
    #[must_use]
    pub fn rows(&self, stream: &str) -> Vec<(u64, String, String)> {
        let mut at = 0;
        let mut rows = Vec::new();
        for e in &self.lines {
            let (from, to) = (at, at + e.len());
            at = to;
            if stream == "both" || e.stream() == stream {
                let text: Vec<u8> = self.text.range(from..to).copied().collect();
                let line = String::from_utf8_lossy(&text).into_owned();
                rows.push((e.n, e.stream().to_string(), line));
            }
        }
        rows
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
    (job.line_ring.rows(stream), job.line_ring.dropped())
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
