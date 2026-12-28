//! THE IN-APP TERMINAL: the pane on an exec agent's PTY job, never on an id the shell knows
//! ahead.
//!
//! The shell drives it as the operator. Attaching is CLIENT-SIDE, because `boot` starts
//! nothing: `status` finds a live PTY job and re-attaches to it (its `output` ring is the
//! replay), or `start`s its program: the one line its record allows.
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
        return done(Err(crate::text("run.no_command", &[]))).await;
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
            Some(e) => Err(crate::text(
                "run.not_created",
                &[("exec", &exec), ("why", e)],
            )),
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
        return done(Err(crate::text("run.no_command", &[]))).await;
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
                    Some(e) => Err(crate::text("run.not_started", &[("id", &id), ("why", e)])),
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
/// `start`: the one line its record allows.
pub async fn open(host: &Host, id: &str, cols: u16, rows: u16, done: Done<Result<Attach, String>>) {
    let id = id.to_string();
    if !host.kernel.exists(&id) {
        return done(Err(crate::text("terminal.gone", &[("id", &id)]))).await;
    }
    // the program: the argv its one line names (what `run` gave)
    let Some(argv) = recorded(host, &id).filter(|a| !a.is_empty()) else {
        return done(Err(crate::text("terminal.no_line", &[("id", &id)]))).await;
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
        let start = start_of(&argv, cols, rows);
        let shown = argv.join(" ");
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
                        Some(why) => Err(crate::text(
                            "terminal.not_started",
                            &[("id", &id), ("shown", &shown.to_string()), ("why", why)],
                        )),
                        None => Err(crate::text(
                            "terminal.no_job",
                            &[("id", &id), ("r", &r.to_string())],
                        )),
                    }
                }
            })
            .await;
        })
        .await;
    })
    .await;
}

/// The PTY `start` of a terminal's program, `argv`.
fn start_of(argv: &[String], cols: u16, rows: u16) -> Value {
    let mut start = json!({"type": "start", "pty": {"cols": cols, "rows": rows}});
    if let Some((cmd, args)) = argv.split_first() {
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

    /// A terminal's start names the program its one line allows.
    #[test]
    fn a_terminal_starts_the_line_its_record_allows() {
        let argv = ["echo".to_string(), "hi".to_string()];
        assert_eq!(
            start_of(&argv, 80, 24),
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

    use crate::kern::scripted::{host, Asked, Scripted};
    use fantastic_host::cps::run;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(ToString::to_string).collect()
    }

    const EXEC: &str = fantastic_exec_bridge::HANDLER_MODULE;

    /// A canvas, and an exec agent `cell` that may run `echo hi`, its bundle answering as
    /// `replies` say.
    fn world(tag: &str, replies: Value) -> (Host, std::path::PathBuf, Asked) {
        let (leg, asked) = Scripted::new(replies);
        let agents = [
            ("board", fantastic_canvas::HANDLER_MODULE, json!({})),
            ("cell", EXEC, line_record(&argv(&["echo", "hi"]))),
            ("bare", EXEC, json!({})),
        ];
        let (h, dir) = host(tag, json!({}), &agents, vec![(EXEC, leg)]);
        (h, dir, asked)
    }

    /// `run COMMAND`: the cell is on the canvas, may run that line alone and nothing is
    /// started; with the canvas its program is started, and a refused start is said.
    #[tokio::test]
    async fn a_run_makes_a_cell_for_that_one_line_and_starts_it_with_the_canvas() {
        let line = argv(&["echo", "a b"]);
        let (h, dir, mut asked) = world("run-cell", json!({}));
        let id = run(|d| run_cell(&h, &line, d)).await.unwrap();
        let rec = h.kernel.resolve_target(&id).expect("the cell").record();
        assert_eq!(rec.parent_id.as_deref(), Some("board"));
        assert_eq!(rec.handler_module.as_deref(), Some(EXEC));
        assert_eq!(argv_of(&rec.meta["allowed"]), Some(line.clone()));
        // its place is the call's `meta`, the canvas's to read: the record holds none of it
        let made = h.kernel.rows.all().into_iter().map(Value::Object);
        let made: Vec<Value> = made.filter(|r| r["verb"] == "create_agent").collect();
        let [made] = made.as_slice() else {
            panic!("made once: {made:?}");
        };
        let place = &made["payload"]["meta"];
        assert!(
            place["w"].as_u64() > Some(0) && place["h"].as_u64() > Some(0),
            "it has a place: {made}"
        );
        assert_eq!(asked.verbs(), Vec::<String>::new(), "nothing is started");

        let id = run(|d| canvas_cell(&h, &line, d)).await.unwrap();
        assert!(h.kernel.exists(&id));
        let start = asked.of("start");
        assert_eq!(start["command"], "echo");
        assert_eq!(start["args"], json!(["a b"]));
        assert_eq!(start["pty"], json!({"cols": 80, "rows": 24}));
        let _ = std::fs::remove_dir_all(&dir);

        let (h, dir, _) = world(
            "run-refused",
            json!({"start": {"error": "no such program"}}),
        );
        let e = run(|d| canvas_cell(&h, &line, d)).await.unwrap_err();
        assert!(
            e.starts_with("`run_") && e.ends_with("did not start: no such program"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `run` that cannot be placed says why, with and without the canvas, and makes no cell.
    #[tokio::test]
    async fn a_run_with_no_command_no_canvas_or_no_exec_bundle_is_refused() {
        let line = argv(&["echo"]);
        let both = async |h: &Host, line: &[String]| {
            let cell = run(|d| run_cell(h, line, d)).await.unwrap_err();
            let started = run(|d| canvas_cell(h, line, d)).await.unwrap_err();
            [cell, started]
        };
        let (h, dir) = host("run-none", json!({}), &[], vec![]);
        assert_eq!(both(&h, &[]).await, ["run: no command"; 2]);
        for e in both(&h, &line).await {
            assert!(e.contains("holds no canvas"), "{e}");
        }
        let _ = std::fs::remove_dir_all(&dir);

        // a kernel that cannot run an exec agent
        let board = [("board", fantastic_canvas::HANDLER_MODULE, json!({}))];
        let (h, dir) = host("run-no-exec", json!({}), &board, vec![]);
        for e in both(&h, &line).await {
            assert!(e.starts_with("could not create `run_"), "{e}");
        }
        let board = h.kernel.resolve_target("board").unwrap();
        assert!(board.child_ids().is_empty(), "no cell is left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opening a pane: a live PTY job is attached with what it printed and never doubled;
    /// with none the program is started at the pane's size.
    #[tokio::test]
    async fn opening_attaches_the_live_job_or_starts_the_program() {
        let live = json!({"jobs": [{"job_id": 3, "pty": true, "status": "running"}]});
        let replies = json!({"status": live, "output": {"output": "ready> "}});
        let (h, dir, mut asked) = world("open-live", replies);
        let got = run(|d| open(&h, "cell", 100, 30, d)).await;
        let want = Attach {
            job_id: 3,
            replay: "ready> ".into(),
        };
        assert_eq!(got, Ok(want));
        assert_eq!(asked.verbs(), ["status", "output"], "no second program");
        let _ = std::fs::remove_dir_all(&dir);

        let replies = json!({"status": {"jobs": []}, "start": {"job_id": 8}});
        let (h, dir, mut asked) = world("open-start", replies);
        let got = run(|d| open(&h, "cell", 100, 30, d)).await;
        let want = Attach {
            job_id: 8,
            replay: String::new(),
        };
        assert_eq!(got, Ok(want));
        let start = asked.of("start");
        assert_eq!(
            (&start["command"], &start["args"]),
            (&json!("echo"), &json!(["hi"]))
        );
        assert_eq!(start["pty"], json!({"cols": 100, "rows": 30}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each step of an open that is refused ends it there, with that step named.
    #[tokio::test]
    async fn an_open_that_cannot_go_on_says_at_which_step() {
        let live = json!({"jobs": [{"job_id": 3, "pty": true, "status": "running"}]});
        for (tag, id, replies, says, asks) in [
            ("bare", "bare", json!({}), "`bare` allows no line to run", 0),
            (
                "status",
                "cell",
                json!({"status": {"error": "gone"}}),
                "`cell` status: gone",
                1,
            ),
            (
                "output",
                "cell",
                json!({"status": live, "output": {"error": "no such job"}}),
                "`cell` output: no such job",
                2,
            ),
            (
                "start",
                "cell",
                json!({"start": {"error": "no pty left"}}),
                "`cell` did not start echo hi: no pty left",
                2,
            ),
            (
                "nameless",
                "cell",
                json!({"start": {"status": "running"}}),
                "`cell` start named no job: {\"status\":\"running\"}",
                2,
            ),
        ] {
            let (h, dir, mut asked) = world(&format!("open-refused-{tag}"), replies);
            let e = run(|d| open(&h, id, 80, 24, d)).await.unwrap_err();
            assert_eq!(e, says);
            assert_eq!(
                asked.verbs().len(),
                asks,
                "{tag}: nothing after the refusal"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
