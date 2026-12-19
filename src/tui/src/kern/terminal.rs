//! THE IN-APP TERMINAL: a terminal is an exec agent a canvas holds (#920), found by its
//! bundle (`exec_bridge.tools`) and its place, never by an id the shell knows. The blueprint
//! declares one (`term`, under the canvas, `shell: true`: it runs the human's `$SHELL`); the
//! canvas page shows it as a terminal cell, and `t` in the tree shows it in a pane here.
//!
//! The shell drives it as the operator. Attaching is CLIENT-SIDE, because `boot` starts
//! nothing: `status` finds a live PTY job and re-attaches to it (its `output` ring is the
//! replay), or `start`s its program: the one line its record allows, else its shell. Closing
//! the pane detaches it; the job goes on in its cell.
//!
//! `fantastic run COMMAND [ARGS…]` (`recipe.rs`): an exec agent `run_<hex>` on the canvas
//! that may run exactly that argv (the user's own program from `$PATH`, as is, at their
//! discretion): a terminal cell there. Without the canvas the pane attaches to it
//! ([`run_cell`]); with it, the cell is started at once ([`canvas_cell`]).

use serde_json::{json, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

/// The PTY job a pane draws, and what it printed before the pane attached.
#[derive(Debug, Clone, PartialEq)]
pub struct Attach {
    /// The job's kernel task id — an INTEGER, as `start`/`status`/`ps` report it.
    pub job_id: i64,
    pub replay: String,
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

/// The size of a terminal cell `run` places, and the PTY it starts at (the page
/// resizes it to the frame when it attaches).
const CELL_META: (u32, u32, u32, u32) = (0, 0, 720, 420);
const CELL_PTY: (u16, u16) = (80, 24);

/// `run COMMAND…`: an exec agent `run_<hex>` under the canvas (found by its bundle, #920)
/// that may run exactly `argv`, made with a `meta` that places its cell; the canvas shows it
/// as a terminal. `done` gets its id. Nothing is started: the pane attaches to it ([`open`]).
pub async fn run_cell(host: &Host, argv: &[String], done: Done<Result<String, String>>) {
    if argv.is_empty() {
        return done(Err("run: no command".to_string())).await;
    }
    let canvas = match fantastic_host::find::canvas(&host.kernel) {
        Ok(c) => c,
        Err(e) => return done(Err(e)).await,
    };
    let exec = format!("run_{}", fantastic_canvas::hex8());
    let mut create = exec_spec(&canvas, &exec, argv);
    let (x, y, w, h) = CELL_META;
    create["meta"] = json!({"x": x, "y": y, "w": w, "h": h});
    create["display_name"] = json!(argv.join(" "));
    host.operator_then("kernel", create, move |out| async move {
        done(match out.result.get("error").and_then(Value::as_str) {
            Some(e) => Err(format!("could not create `{exec}`: {e}")),
            None => Ok(exec),
        })
        .await;
    })
    .await;
}

/// `run COMMAND…` with the canvas: the cell [`run_cell`] makes, then started (a PTY job of
/// `argv`) as the operator. `done` gets the exec agent's id. Each step is sent when the one
/// before settled.
pub async fn canvas_cell(host: &Host, argv: &[String], done: Done<Result<String, String>>) {
    let Some((cmd, args)) = argv.split_first() else {
        return done(Err("run: no command".to_string())).await;
    };
    let start = json!({"type": "start", "command": cmd, "args": args, "pty": {"cols": CELL_PTY.0, "rows": CELL_PTY.1}});
    let h2 = host.clone();
    run_cell(
        host,
        argv,
        fantastic_host::cps::done(move |r: Result<String, String>| async move {
            let exec = match r {
                Ok(e) => e,
                Err(e) => return done(Err(e)).await,
            };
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
        }),
    )
    .await;
}

/// Attach to terminal `id`'s live PTY job, or start its program at `cols`×`rows`; `done`
/// gets what the pane draws. The chain: `status`, then `output` (a live job is re-attached) or
/// `start`: the one line its record allows, else (no `allowed` line) its shell (`shell`).
pub async fn open(host: &Host, id: &str, cols: u16, rows: u16, done: Done<Result<Attach, String>>) {
    let id = id.to_string();
    if !host.kernel.exists(&id) {
        return done(Err(format!("no terminal `{id}` in the tree"))).await;
    }
    // the program: the argv its one line names (what `run` gave), else its shell
    let argv = recorded(host, &id).filter(|a| !a.is_empty());
    // A live PTY job is re-attached, never doubled.
    let h = host.clone();
    let term = id.clone();
    host.operator_then(&term, json!({"type": "status"}), move |st| async move {
        if let Some(e) = st.result.get("error").and_then(Value::as_str) {
            return done(Err(format!("`{id}` status: {e}"))).await;
        }
        if let Some(job_id) = live_pty(&st.result) {
            return h
                .operator_then(
                    &id.clone(),
                    json!({"type": "output", "job_id": job_id}),
                    move |r| async move {
                        if let Some(e) = r.result.get("error").and_then(Value::as_str) {
                            return done(Err(format!("`{id}` output: {e}"))).await;
                        }
                        let replay = r
                            .result
                            .get("output")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        done(Ok(Attach { job_id, replay })).await;
                    },
                )
                .await;
        }
        let start = start_of(argv.as_deref(), cols, rows);
        let shown = argv.map_or_else(|| "its shell".to_string(), |a| a.join(" "));
        // the start is acked with the job id; the program's end comes to the pane as `job_done`
        h.operator_then(&id.clone(), start, move |r| async move {
            done(match r.result.get("job_id").and_then(Value::as_i64) {
                Some(job_id) => Ok(Attach {
                    job_id,
                    replay: String::new(),
                }),
                None => {
                    let r = r.result;
                    let e = r.get("error").and_then(Value::as_str);
                    let why = r.get("reason").and_then(Value::as_str).or(e);
                    match why {
                        Some(why) => Err(format!("`{id}` did not start {shown}: {why}")),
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

/// The PTY `start` of a terminal's program: `argv`, or with none the record's shell (a PTY
/// start that names no command runs it).
fn start_of(argv: Option<&[String]>, cols: u16, rows: u16) -> Value {
    let mut start = json!({"type": "start", "pty": {"cols": cols, "rows": rows}});
    if let Some((cmd, args)) = argv.and_then(|a| a.split_first()) {
        start["command"] = json!(cmd);
        start["args"] = json!(args);
    }
    start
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

#[cfg(test)]
mod tests {
    use super::*;

    /// #920: a terminal is an exec agent a canvas holds; the blueprint declares one, `term`,
    /// that runs its shell: its start names no command.
    #[test]
    fn a_terminal_with_no_allowed_line_starts_its_shell() {
        assert_eq!(
            start_of(None, 80, 24),
            json!({"type": "start", "pty": {"cols": 80, "rows": 24}})
        );
        let argv = ["echo".to_string(), "hi".to_string()];
        assert_eq!(
            start_of(Some(&argv), 80, 24),
            json!({"type": "start", "pty": {"cols": 80, "rows": 24}, "command": "echo", "args": ["hi"]})
        );
    }

    /// No such terminal: `open` says so from its call, and starts nothing.
    #[tokio::test]
    async fn opening_a_terminal_that_is_not_here_is_said() {
        let (h, dir) = fantastic_canvas::testing::host("term-open").await;
        let r = fantastic_host::cps::run(|d| open(&h, "nobody", 80, 24, d)).await;
        assert!(r.unwrap_err().contains("no terminal `nobody`"));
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
