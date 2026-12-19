//! THE IN-APP TERMINAL, as an agent. `t` in the tree opens it and `t` again
//! closes it.
//!
//! It is an `exec_bridge` agent under the person, which no blueprint seeds: the root
//! names its id (`term_id`, default `term`) and the person (`person_id`, #1125),
//! running ONE PTY job: the human's `$SHELL`. It sits in the tree like everything
//! else, and a coder run inside it reaches the kernel the same way any other
//! client does.
//!
//! Opening sets its `allowed` to exactly the line it runs (it runs in the project
//! dir and inherits this process's environment): `t` makes `term` with
//! `create_agent`. The shell drives it as the operator. Attaching is
//! CLIENT-SIDE, because `boot` starts nothing: `status` finds a live PTY job and
//! re-attaches to it (its `output` ring is the replay), or `start`s the shell.
//! Closing is a `delete_agent`; the job dies with it.
//!
//! `fantastic run COMMAND [ARGS…]` (`recipe.rs`): `term` runs exactly that argv
//! instead of the shell — the user's own program from `$PATH`, as is, at their
//! discretion. The argv is `term`'s one allowed line (read back by `recorded`), so a re-attach starts
//! the same program; a different `run` remakes `term`. With the canvas the same
//! program runs in an exec agent on the canvas instead, a terminal cell there
//! ([`canvas_cell`]).

use serde_json::{json, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

/// The terminal's agent id: the one the root names (`term_id`).
pub fn term_id(host: &Host) -> Result<String, String> {
    host.root_id(fantastic_host::ids::TERM)
}

/// The PTY job a pane draws, and what it printed before the pane attached.
#[derive(Debug, Clone, PartialEq)]
pub struct Attach {
    /// The job's kernel task id — an INTEGER, as `start`/`status`/`ps` report it.
    pub job_id: i64,
    pub replay: String,
}

/// The shell the terminal runs. `$SHELL` (`%COMSPEC%` on Windows, `sys`), and
/// nothing is guessed when it is unset.
fn shell() -> Result<String, String> {
    let var = crate::sys::SHELL_VAR;
    match std::env::var(var) {
        Ok(s) if !s.trim().is_empty() => Ok(s),
        _ => Err(format!(
            "{var} is not set — the terminal runs ${var} and guesses no other"
        )),
    }
}

/// The `allowed` pattern that admits exactly `line` (the joined argv) and no
/// other command.
fn exactly(line: &str) -> String {
    regex::escape(line)
}

/// The exec record fields that run `argv` and nothing else: the exact line
/// allowed, in the directory the user ran us in (the process cwd), with the
/// human's whole environment — the human's own program gets the human's env.
fn line_record(argv: &[String]) -> Value {
    let line = fantastic_exec_bridge::shlex_join(argv);
    json!({"allowed": [exactly(&line)], "cwd": ".", "inherit_env": ["*"]})
}

/// Undo [`exactly`]: the line a `regex::escape`d pattern admits (every `\`
/// escapes the char after it).
fn unescape(pat: &str) -> String {
    let mut out = String::with_capacity(pat.len());
    let mut it = pat.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(n) = it.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Split a line `shlex_join` made back into its argv: tokens split on blanks,
/// `'…'` literal, `"…"` with `\` escaping `"` and `\`. `None` on an unclosed quote.
fn shlex_split(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut live = false;
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                live = true;
                loop {
                    match it.next()? {
                        '\'' => break,
                        ch => cur.push(ch),
                    }
                }
            }
            '"' => {
                live = true;
                loop {
                    match it.next()? {
                        '"' => break,
                        '\\' => cur.push(it.next()?),
                        ch => cur.push(ch),
                    }
                }
            }
            c if c.is_whitespace() => {
                if live {
                    out.push(std::mem::take(&mut cur));
                    live = false;
                }
            }
            ch => {
                live = true;
                cur.push(ch);
            }
        }
    }
    if live {
        out.push(cur);
    }
    Some(out)
}

/// The argv `term`'s record names (`run`), if any: its ONE allowed line
/// ([`line_record`]), unwrapped and split.
fn recorded(host: &Host, id: &str) -> Option<Vec<String>> {
    let a = host.kernel.resolve_target(id)?;
    let meta = a.record().meta.clone();
    argv_of(meta.get("allowed")?)
}

/// The argv a record's `allowed` list names: exactly one pattern, an
/// [`exactly`] line.
fn argv_of(allowed: &Value) -> Option<Vec<String>> {
    let [pat] = allowed.as_array()?.as_slice() else {
        return None;
    };
    shlex_split(&unescape(pat.as_str()?))
}

/// `run COMMAND…` in the terminal UI: `term` will run exactly `argv`. A `term`
/// running anything else is removed first (its job dies with it); the pane
/// attaches as for `t` ([`open`] starts the recorded argv). `done` is told when the
/// last call settled.
pub async fn prepare_run(host: &Host, argv: &[String], done: Done<Result<(), String>>) {
    let id = match term_id(host) {
        Ok(id) => id,
        Err(e) => return done(Err(e)).await,
    };
    if host.kernel.exists(&id) {
        if recorded(host, &id).as_deref() == Some(argv) {
            return done(Ok(())).await;
        }
        let (h, argv) = (host.clone(), argv.to_vec());
        return close(
            host,
            fantastic_host::cps::done(move |r: Result<(), String>| async move {
                match r {
                    Ok(()) => create(&h, &argv, done).await,
                    Err(e) => done(Err(e)).await,
                }
            }),
        )
        .await;
    }
    create(host, argv, done).await
}

/// The `create_agent` of an exec agent under `parent` running exactly `argv`.
fn exec_spec(parent: &str, id: &str, argv: &[String]) -> Value {
    let mut create = json!({
        "type": "create_agent",
        "parent_id": parent,
        "id": id,
        "handler_module": fantastic_exec_bridge::HANDLER_MODULE,
    });
    if let (Some(c), Value::Object(f)) = (create.as_object_mut(), line_record(argv)) {
        c.extend(f);
    }
    create
}

/// Create the terminal under the person (the ids the root names), running exactly `argv`.
/// It holds no lines.
async fn create(host: &Host, argv: &[String], done: Done<Result<(), String>>) {
    let (id, person) = match (term_id(host), host.root_id(fantastic_host::ids::PERSON)) {
        (Ok(id), Ok(person)) => (id, person),
        (Err(e), _) | (_, Err(e)) => return done(Err(e)).await,
    };
    let create = exec_spec(&person, &id, argv);
    host.operator_then("kernel", create, move |out| async move {
        done(match out.result.get("error").and_then(Value::as_str) {
            Some(e) => Err(format!("could not create `{id}`: {e}")),
            None => Ok(()),
        })
        .await;
    })
    .await;
}

/// The size of a terminal cell `run` places, and the PTY it starts at (the page
/// resizes it to the frame when it attaches).
const CELL_META: (u32, u32, u32, u32) = (0, 0, 720, 420);
const CELL_PTY: (u16, u16) = (80, 24);

/// `run COMMAND…` with the canvas: an exec agent `run_<hex>` under the main canvas (the
/// root's `canvas_id`) that may
/// run exactly `argv`, made with a `meta` that places its cell, then started (a PTY job
/// of `argv`) as the operator; the canvas shows it as a terminal. `done` gets the exec
/// agent's id. Each step is sent when the one before settled.
pub async fn canvas_cell(host: &Host, argv: &[String], done: Done<Result<String, String>>) {
    let Some((cmd, args)) = argv.split_first() else {
        return done(Err("run: no command".to_string())).await;
    };
    let canvas = match host.root_id(fantastic_host::ids::CANVAS) {
        Ok(c) => c,
        Err(e) => return done(Err(e)).await,
    };
    let exec = format!("run_{}", fantastic_canvas::hex8());
    let mut create = exec_spec(&canvas, &exec, argv);
    let (x, y, w, h) = CELL_META;
    create["meta"] = json!({"x": x, "y": y, "w": w, "h": h});
    create["display_name"] = json!(argv.join(" "));
    let start = json!({"type": "start", "command": cmd, "args": args, "pty": {"cols": CELL_PTY.0, "rows": CELL_PTY.1}});
    let h2 = host.clone();
    host.operator_then("kernel", create, move |out| async move {
        if let Some(e) = out.result.get("error").and_then(Value::as_str) {
            return done(Err(format!("could not create `{exec}`: {e}"))).await;
        }
        // the start is acked with the job id; the program's end comes as its own message
        let id = exec.clone();
        h2.operator_then(&exec, start, move |r| async move {
            done(match r.result.get("error").and_then(Value::as_str) {
                Some(e) => Err(format!("`{id}` did not start: {e}")),
                None => Ok(id),
            })
            .await;
        })
        .await;
    })
    .await;
}

/// Make `term` (created running the human's shell when it is missing), then
/// attach to its live PTY job or start one at `cols`×`rows`; `done` gets what the pane
/// draws. The chain: `create` when missing, `status`, then `output` (a live job is
/// re-attached) or `start`.
pub async fn open(host: &Host, cols: u16, rows: u16, done: Done<Result<Attach, String>>) {
    let id = match term_id(host) {
        Ok(id) => id,
        Err(e) => return done(Err(e)).await,
    };
    if host.kernel.exists(&id) {
        return opened(host.clone(), cols, rows, done).await;
    }
    let argv = match shell() {
        Ok(sh) => vec![sh],
        Err(e) => return done(Err(e)).await,
    };
    let h = host.clone();
    create(
        host,
        &argv,
        fantastic_host::cps::done(move |r: Result<(), String>| async move {
            match r {
                Ok(()) => opened(h, cols, rows, done).await,
                Err(e) => done(Err(e)).await,
            }
        }),
    )
    .await;
}

/// The terminal exists: read its state, and attach or start.
async fn opened(host: Host, cols: u16, rows: u16, done: Done<Result<Attach, String>>) {
    let id = match term_id(&host) {
        Ok(id) => id,
        Err(e) => return done(Err(e)).await,
    };
    // the program: the argv its one line names (the shell, or what `run` gave)
    let Some(argv) = recorded(&host, &id).filter(|a| !a.is_empty()) else {
        return done(Err(format!("`{id}` names no one allowed line to run"))).await;
    };
    // A live PTY job is re-attached, never doubled.
    let h = host.clone();
    let term = id.clone();
    host.operator_then(&term, json!({"type": "status"}), move |st| async move {
        if let Some(e) = st.result.get("error").and_then(Value::as_str) {
            return done(Err(format!("`{id}` status: {e}"))).await;
        }
        if let Some(job_id) = live_pty(&st.result) {
            return h
                .operator_then(&id.clone(), json!({"type": "output", "job_id": job_id}), move |r| async move {
                    if let Some(e) = r.result.get("error").and_then(Value::as_str) {
                        return done(Err(format!("`{id}` output: {e}"))).await;
                    }
                    let replay = r.result.get("output").and_then(Value::as_str).unwrap_or_default().to_string();
                    done(Ok(Attach { job_id, replay })).await;
                })
                .await;
        }
        let start = json!({"type": "start", "command": argv[0], "args": &argv[1..], "pty": {"cols": cols, "rows": rows}});
        // the start is acked with the job id; the shell's end comes to the pane as `job_done`
        h.operator_then(&id.clone(), start, move |r| async move {
            done(match r.result.get("job_id").and_then(Value::as_i64) {
                Some(job_id) => Ok(Attach { job_id, replay: String::new() }),
                None => {
                    let r = r.result;
                    let e = r.get("error").and_then(Value::as_str);
                    let why = r.get("reason").and_then(Value::as_str).or(e);
                    match why {
                        Some(why) => Err(format!("`{id}` did not start {}: {why}", argv.join(" "))),
                        None => Err(format!("`{id}` start named no job: {r}")),
                    }
                }
            })
            .await;
        })
        .await;
    })
    .await;
}

/// The first running PTY job in a `status` reply.
fn live_pty(status: &Value) -> Option<i64> {
    status.get("jobs")?.as_array()?.iter().find_map(|j| {
        let live = j.get("pty").and_then(Value::as_bool) == Some(true)
            && j.get("status").and_then(Value::as_str) == Some("running");
        live.then(|| j.get("job_id").and_then(Value::as_i64))
            .flatten()
    })
}

/// Delete the terminal; its PTY job dies with it. The next `t` makes it again.
pub async fn close(host: &Host, done: Done<Result<(), String>>) {
    let id = match term_id(host) {
        Ok(id) => id,
        Err(e) => return done(Err(e)).await,
    };
    host.operator_then(
        "kernel",
        json!({"type": "delete_agent", "id": id}),
        move |out| async move {
            done(match out.result.get("error").and_then(Value::as_str) {
                Some(e) => Err(format!("could not close `{id}`: {e}")),
                None => Ok(()),
            })
            .await;
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `close` is a call: its refusal (no such agent) is the answer it gives, from the settle.
    #[tokio::test]
    async fn close_answers_from_its_call() {
        let (h, dir) = fantastic_canvas::testing::host("term-close").await;
        let r = fantastic_host::cps::run(|d| close(&h, d)).await;
        assert!(r.is_err(), "no `term` here to close: {r:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_running_pty_job_is_reattached() {
        let st = json!({"jobs": [
            {"job_id": 1, "pty": false, "status": "running"},
            {"job_id": 2, "pty": true, "status": "done"},
            {"job_id": 3, "pty": true, "status": "running"},
        ]});
        assert_eq!(live_pty(&st), Some(3));
        assert_eq!(live_pty(&json!({"jobs": []})), None);
    }

    #[test]
    fn the_allowlist_admits_the_shell_line_and_nothing_else() {
        let line = fantastic_exec_bridge::shlex_join(&["/bin/zsh".to_string()]);
        let re = regex::Regex::new(&format!("^(?:{})$", exactly(&line))).unwrap();
        assert!(re.is_match("/bin/zsh"));
        assert!(!re.is_match("/bin/zsh -c id"));
        assert!(!re.is_match("/bin/zsha"));
    }

    #[test]
    fn the_recorded_argv_is_read_back_from_the_allowed_line() {
        for argv in [
            vec!["/bin/zsh".to_string()],
            vec!["echo".into(), "hi-42".into()],
            vec!["sh".into(), "-c".into(), "a b|c (d) [e] $x.y+z".into()],
            vec!["x".into(), "".into(), "it's".into()],
        ] {
            let rec = line_record(&argv);
            assert_eq!(argv_of(&rec["allowed"]), Some(argv.clone()), "{rec}");
        }
        assert_eq!(argv_of(&json!([])), None);
        assert_eq!(argv_of(&json!(["a", "b"])), None);
        assert_eq!(shlex_split("a 'b"), None);
    }
}
