//! THE ENGINE: one child process per agent, spoken to line by line.
//!
//! The protocol (Strata's `ink_serve`): the engine prints `READY` once it has loaded;
//! each request is one line `GEN <max_new> [k=v ...] <ids>`, and the reply is one
//! `T <id>` line per generated token, then `DONE`. Lines the engine prints before
//! `READY` are its own start-up output: they are skipped and kept for the error of an
//! engine that exits before it is ready.
//!
//! The engine of an agent is started on its first request and kept for the next ones.
//! A request whose reply was not read to its `DONE` (a stop string matched, the pass
//! was cancelled) leaves the rest owed: the next request reads it off first. An engine
//! that exits, breaks the protocol or goes quiet is dropped (the child is killed with
//! it), and the next request starts a new one.

use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fantastic_ai::provider::{within, ProviderError};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines};

use crate::{BACKEND, REFUSALS};

/// How many of the engine's last output lines an error quotes.
const TAIL_LINES: usize = 20;

/// The engine's output lines kept for an error (its start-up output and its stderr).
pub(crate) type Tail = Arc<Mutex<VecDeque<String>>>;

/// One line of a reply.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line {
    /// `T <id>`: one generated token.
    Token(u32),
    /// `DONE`: the reply is over.
    Done,
    /// Anything else: a broken protocol.
    Other(String),
}

/// One reply line read.
pub(crate) fn parse_line(line: &str) -> Line {
    let line = line.trim_end_matches('\r');
    if line == "DONE" || line.starts_with("DONE ") {
        return Line::Done;
    }
    match line.strip_prefix("T ").map(|id| id.trim().parse::<u32>()) {
        Some(Ok(id)) => Line::Token(id),
        _ => Line::Other(line.to_string()),
    }
}

/// The request line: `GEN <max_new> [k=v ...] <ids>`, ids and pairs separated by one space.
pub(crate) fn gen_line(max_new: u64, params: &[(String, String)], ids: &[u32]) -> String {
    let mut out = format!("GEN {max_new}");
    for (k, v) in params {
        out.push(' ');
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    for id in ids {
        out.push(' ');
        out.push_str(&id.to_string());
    }
    out.push('\n');
    out
}

/// A running engine: its child process (absent for a session over in-process pipes) and
/// the two pipes.
pub(crate) struct Session {
    lines: Lines<BufReader<Box<dyn AsyncRead + Send + Unpin>>>,
    input: Box<dyn AsyncWrite + Send + Unpin>,
    /// A request was sent whose `DONE` has not been read.
    pub(crate) owed: bool,
    /// What the engine printed last: before `READY`, and on its stderr.
    tail: Tail,
    /// The child; dropping it kills the process (`kill_on_drop`).
    _child: Option<tokio::process::Child>,
}

/// What an engine is called in an error: its command line.
pub(crate) fn label(command: &[String]) -> String {
    command.join(" ")
}

impl Session {
    /// Start `command` (program, then its arguments) and wait for its `READY`, each line
    /// within `idle`.
    pub(crate) async fn spawn(command: &[String], idle: Duration) -> Result<Self, ProviderError> {
        let (program, args) = command.split_first().ok_or_else(|| {
            ProviderError::value_error(REFUSALS.render("no_program", &[("backend", BACKEND)]))
        })?;
        let mut start = tokio::process::Command::new(program);
        start
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // the OS reads the program first: off the threads the agents share
        let started = tokio::task::spawn_blocking(move || start.spawn()).await;
        let mut child = started
            .unwrap_or_else(|e| Err(std::io::Error::other(e)))
            .map_err(|e| {
                ProviderError::permanent(
                    REFUSALS.render(
                        "did_not_start",
                        &[
                            ("backend", BACKEND),
                            ("engine", &label(command)),
                            ("e", &e.to_string()),
                        ],
                    ),
                    fantastic_kernel::refusal::NOT_FOUND,
                )
            })?;
        let tail: Tail = Arc::default();
        if let Some(err) = child.stderr.take() {
            let tail = Arc::clone(&tail);
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    keep(&tail, l);
                }
            });
        }
        let stdout = child.stdout.take().expect("stdout is piped");
        let stdin = child.stdin.take().expect("stdin is piped");
        let mut session = Self::over(Box::new(stdout), Box::new(stdin), tail, Some(child));
        session.ready(command, idle).await?;
        Ok(session)
    }

    /// A session over `output` (what the engine prints) and `input` (what it reads).
    pub(crate) fn over(
        output: Box<dyn AsyncRead + Send + Unpin>,
        input: Box<dyn AsyncWrite + Send + Unpin>,
        tail: Tail,
        child: Option<tokio::process::Child>,
    ) -> Self {
        Self {
            lines: BufReader::new(output).lines(),
            input,
            owed: false,
            tail,
            _child: child,
        }
    }

    /// Read up to the `READY` line, keeping what comes before it.
    pub(crate) async fn ready(
        &mut self,
        command: &[String],
        idle: Duration,
    ) -> Result<(), ProviderError> {
        loop {
            match self.next_line(command, idle).await? {
                Some(l) if l.trim_end_matches('\r') == "READY" => return Ok(()),
                Some(l) => keep(&self.tail, l),
                None => {
                    return Err(ProviderError::raised(REFUSALS.render(
                        "exited_before_ready",
                        &[
                            ("backend", BACKEND),
                            ("engine", &label(command)),
                            ("tail", &self.tail_text()),
                        ],
                    )))
                }
            }
        }
    }

    /// The next line the engine prints, within `idle`; `None` at its end.
    pub(crate) async fn next_line(
        &mut self,
        command: &[String],
        idle: Duration,
    ) -> Result<Option<String>, ProviderError> {
        match within(idle, self.lines.next_line()).await {
            Ok(Ok(l)) => Ok(l),
            Ok(Err(e)) => Err(ProviderError::transport(REFUSALS.render(
                "reading_failed",
                &[
                    ("backend", BACKEND),
                    ("engine", &label(command)),
                    ("e", &e.to_string()),
                ],
            ))),
            Err(stalled) => Err(stalled.error(BACKEND, &label(command))),
        }
    }

    /// Read off what an earlier request still owes, up to its `DONE`.
    pub(crate) async fn settle(
        &mut self,
        command: &[String],
        idle: Duration,
    ) -> Result<(), ProviderError> {
        while self.owed {
            match self.next_line(command, idle).await? {
                Some(l) => match parse_line(&l) {
                    Line::Done => self.owed = false,
                    Line::Token(_) => {}
                    Line::Other(o) => return Err(self.broken(command, &o)),
                },
                None => return Err(self.exited(command)),
            }
        }
        Ok(())
    }

    /// Send one request line; the reply is owed from here on.
    pub(crate) async fn send(
        &mut self,
        command: &[String],
        line: &str,
    ) -> Result<(), ProviderError> {
        self.owed = true;
        let wrote = async {
            self.input.write_all(line.as_bytes()).await?;
            self.input.flush().await
        }
        .await;
        wrote.map_err(|e| {
            ProviderError::transport(REFUSALS.render(
                "writing_failed",
                &[
                    ("backend", BACKEND),
                    ("engine", &label(command)),
                    ("e", &e.to_string()),
                    ("tail", &self.tail_text()),
                ],
            ))
        })
    }

    /// The error of an engine whose output ended mid-reply.
    pub(crate) fn exited(&self, command: &[String]) -> ProviderError {
        ProviderError::transport(REFUSALS.render(
            "exited_mid_reply",
            &[
                ("backend", BACKEND),
                ("engine", &label(command)),
                ("tail", &self.tail_text()),
            ],
        ))
    }

    /// The error of a line that is no part of the protocol.
    pub(crate) fn broken(&self, command: &[String], line: &str) -> ProviderError {
        ProviderError::raised(REFUSALS.render(
            "outside_protocol",
            &[
                ("backend", BACKEND),
                ("engine", &label(command)),
                ("line", &format!("{line:?}")),
            ],
        ))
    }

    /// The kept lines, as an error's tail (empty when none were kept).
    fn tail_text(&self) -> String {
        let tail = self.tail.lock().expect("engine tail");
        if tail.is_empty() {
            String::new()
        } else {
            format!(": {}", tail.iter().cloned().collect::<Vec<_>>().join(" | "))
        }
    }
}

/// Keep `line` among the last [`TAIL_LINES`].
fn keep(tail: &Tail, line: String) {
    let mut t = tail.lock().expect("engine tail");
    if t.len() == TAIL_LINES {
        t.pop_front();
    }
    t.push_back(line);
}

/// THE STOP STRINGS: text is let out only once no stop string can begin in it.
pub(crate) struct Stops {
    stops: Vec<String>,
    held: String,
}

impl Stops {
    /// The scan for `stops` (empty strings are dropped).
    pub(crate) fn new(stops: Vec<String>) -> Self {
        Self {
            stops: stops.into_iter().filter(|s| !s.is_empty()).collect(),
            held: String::new(),
        }
    }

    /// `chunk` added: the text that may go out, and whether a stop string matched (the
    /// text then ends before it, and nothing after it goes out).
    pub(crate) fn push(&mut self, chunk: &str) -> (String, bool) {
        self.held.push_str(chunk);
        if let Some(at) = self
            .stops
            .iter()
            .filter_map(|s| self.held.find(s.as_str()))
            .min()
        {
            let out = self.held[..at].to_string();
            self.held.clear();
            return (out, true);
        }
        // the longest end of the held text that a stop string starts with stays held
        let keep = self
            .stops
            .iter()
            .flat_map(|s| {
                (1..s.len())
                    .rev()
                    .filter(|n| s.is_char_boundary(*n))
                    .map(move |n| &s[..n])
            })
            .filter(|p| self.held.ends_with(p))
            .map(str::len)
            .max()
            .unwrap_or(0);
        let cut = self.held.len() - keep;
        let out = self.held[..cut].to_string();
        self.held.drain(..cut);
        (out, false)
    }

    /// What is still held at the reply's end.
    pub(crate) fn finish(&mut self) -> String {
        std::mem::take(&mut self.held)
    }
}

/// THE DECODE, one id at a time, special tokens kept: a token's text goes out once the
/// ids so far decode to whole characters (a character split over two tokens waits for
/// the second).
pub(crate) struct Detok {
    ids: Vec<u32>,
    prefix: usize,
    read: usize,
}

impl Detok {
    pub(crate) fn new() -> Self {
        Self {
            ids: Vec::new(),
            prefix: 0,
            read: 0,
        }
    }

    /// `id` added: the new text, when there is whole text to let out.
    pub(crate) fn step(
        &mut self,
        tok: &tokenizers::Tokenizer,
        id: u32,
    ) -> Result<Option<String>, String> {
        self.ids.push(id);
        let before = tok
            .decode(&self.ids[self.prefix..self.read], false)
            .map_err(|e| e.to_string())?;
        let now = tok
            .decode(&self.ids[self.prefix..], false)
            .map_err(|e| e.to_string())?;
        if now.len() > before.len() && now.starts_with(&before) && !now.ends_with('\u{FFFD}') {
            let out = now[before.len()..].to_string();
            self.prefix = self.read;
            self.read = self.ids.len();
            return Ok(Some(out));
        }
        Ok(None)
    }

    /// The text of the ids not let out yet, at the reply's end.
    pub(crate) fn finish(&mut self, tok: &tokenizers::Tokenizer) -> Result<String, String> {
        let before = tok
            .decode(&self.ids[self.prefix..self.read], false)
            .map_err(|e| e.to_string())?;
        let now = tok
            .decode(&self.ids[self.prefix..], false)
            .map_err(|e| e.to_string())?;
        self.prefix = self.ids.len();
        self.read = self.ids.len();
        Ok(now
            .strip_prefix(before.as_str())
            .map(str::to_string)
            .unwrap_or_default())
    }
}
