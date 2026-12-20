//! E81 terminal_input_box — what is typed into a terminal cell reaches its
//! program ONCE (owner 2026-10-16: a line typed into `claude` came out repeated
//! from its start). xterm keeps every typed character in its hidden textarea until
//! Enter, Ctrl-C or blur, so an OS text service working on that box (Safari's inline
//! suggestions, Writing Tools) could hand the whole line back as new input:
//!
//! Why whole product: what is typed in a real browser's hidden textarea reaches a real PTY program exactly once.
//!
//! a) a terminal cell runs REC, which logs every read of its raw stdin;
//! b) keys typed one by one reach REC once each, and the box is empty after them;
//! c) the box carries `writingsuggestions="false"` and `autocomplete="off"`;
//! d) an input method's composition, then its commit, reaches REC once, and the
//!    box is empty after it.
//!
//! The page's and the terminal's controls (#923, one wiring check each):
//! e) Ctrl+K (Cmd+K) opens the action popup, its input focused (the page's own key);
//! f) a second terminal, a login shell no one started, is STOPPED: its ▶ start starts it,
//!    and its exec agent then runs a terminal job;
//! g) the shell prints more lines than it shows; scrolled up by the wheel, a press on the
//!    autoscroll chip brings its newest lines back;
//! h) the shell runs `sh mark.sh` (a line into `marks.log`): the cell shows it as its last
//!    command; the host restarts, the cell is STOPPED and offers ▶ run that command: a press runs
//!    it again (a second line).

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::{raw_tty_py, term_cell};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "terminal_input_box", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const REC_BODY: &str = r#"import os, sys
sys.stdout.write("READY\r\n")
sys.stdout.flush()
while True:
    b = os.read(0, 4096)
    with open("keys.log", "ab") as f:
        f.write(b)
"#;
const CELL: &str = "cell_rec";
const TYPED: &str = "MACHINE AGAIN TWO";
const COMMIT: &str = "SEVEN EIGHT";
/// The login-shell terminal of f) to h): placed, its shell not started.
const SHELL: &str = "cell_shell";
/// The command h) runs: a line into `marks.log`, then long enough in the foreground for the shell's
/// last command to be read (once a second).
const MARK_SH: &str = "echo ran >> marks.log\nsleep 3\n";
const MARK: &str = "sh mark.sh";

fn got(log: &std::path::Path) -> String {
    std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

/// The login-shell terminal: an exec agent placed on the canvas, its shell the record's `login`.
fn shell_cell() -> Value {
    json!({"id": SHELL, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "x": 40, "y": 380, "w": 600, "h": 300})
}

/// Whether the shell's exec agent runs a terminal job (its `status`).
async fn shell_runs(rig: &Rig) -> Result<bool> {
    let st = rig.cell_call(SHELL, json!({"type": "status"})).await?;
    Ok(st["jobs"].as_array().is_some_and(|a| a.iter().any(|j| j["pty"] == true && j["status"] == "running")))
}

fn marks(log: &std::path::Path) -> usize {
    got(log).lines().count()
}

/// f) to h): ▶ start, the autoscroll chip and ▶ run the last command, on the login shell.
async fn shell_controls(rig: &mut Rig, pg: &Page, r: &mut Vec<(&'static str, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let term = ui.terminal(SHELL);
    let start = term.part("terminal-start");
    let stopped = ui.until(30.0, || async { start.shown().await }).await?;
    let before = shell_runs(rig).await?;
    if stopped {
        start.click().await?;
    }
    let started = stopped && !before && ui.until(30.0, || async { shell_runs(rig).await }).await?;
    info.insert("start".into(), json!({"stopped": stopped, "ran_before": before, "started": started}));
    r.push(("start_runs_the_shell", started));
    if !started {
        r.push(("autoscroll_brings_the_newest_back", false));
        r.push(("again_runs_the_last_command", false));
        return Ok(());
    }
    // g) more lines than the terminal shows; scrolled up, the chip brings the newest back
    ui.until(30.0, || async { Ok(term.text(None).await?.is_some_and(|t| !t.trim().is_empty())) }).await?;
    term.type_line("seq 1 200").await?;
    ui.until(30.0, || async { Ok(term.text(None).await?.is_some_and(|t| t.lines().any(|l| l.trim() == "200"))) }).await?;
    term.scroll(-2000.0).await?;
    let up = ui.until(10.0, || async { Ok(term.at_bottom().await? == Some(false)) }).await?;
    term.part("terminal.auto").click().await?;
    let back = ui.until(10.0, || async { Ok(term.at_bottom().await? == Some(true)) }).await?;
    info.insert("auto".into(), json!({"scrolled_up": up, "back": back}));
    r.push(("autoscroll_brings_the_newest_back", up && back));
    // h) the last command, then a restart: STOPPED, ▶ run it again
    if cfg!(windows) {
        info.insert("again".into(), json!("not here: Windows has no process table, so no shell's last command is read"));
        return Ok(());
    }
    let log = rig.proj.join("marks.log");
    term.type_line(MARK).await?;
    let last = term.part("terminal.last");
    let shown = ui.until(30.0, || async { Ok(last.text().await?.is_some_and(|t| t.contains(MARK))) }).await?;
    fantastic_e2e::fswatch::until(&log, || marks(&log) >= 1, 10.0).await;
    rig.stop().await;
    rig.start().await?;
    let again = term.part("terminal.again");
    let offered = ui.until(60.0, || async { Ok(again.shown().await? && again.text().await?.is_some_and(|t| t.contains(MARK))) }).await?;
    let n = marks(&log);
    if offered {
        again.click().await?;
    }
    let ran = offered && fantastic_e2e::fswatch::until(&log, || marks(&log) > n, 30.0).await;
    info.insert("again".into(), json!({"last_shown": shown, "offered": offered, "marks_before": n, "marks": marks(&log)}));
    r.push(("again_runs_the_last_command", shown && ran));
    Ok(())
}

async fn drive(rig: &mut Rig, log: &std::path::Path, r: &mut Vec<(&'static str, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let ui = Ui::new(&pg);
    let term = ui.terminal(CELL);
    let up = ui.until(20.0, || async { Ok(term.first_line().await?.is_some_and(|l| l.contains("READY"))) }).await?;
    r.push(("ready", up));
    if !up {
        // what the terminal shows instead (the guest's traceback, a prompt)
        info.insert("screen".into(), json!(term.text(Some(12)).await?));
    }
    // e) the page's own key opens the popup (its input focused); Escape closes it
    let popup = ui.popup();
    let keyed = popup.open_with_key().await;
    if let Err(e) = &keyed {
        info.insert("ctrl_k".into(), json!(e.to_string()));
    }
    let opened = keyed.is_ok() && popup.open().await?;
    r.push(("ctrl_k_opens_the_popup", opened));
    if opened {
        popup.close().await?;
    }
    let bx = term.input();
    bx.focus().await?;
    // one key at a time, as a person types: the next key goes once the program has written the
    // last one (the file's own events); a key delivered twice shows as an extra byte after
    for (i, ch) in TYPED.chars().enumerate() {
        let s = ch.to_string();
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "text": s, "key": s, "unmodifiedText": s})).await?;
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": s})).await?;
        fantastic_e2e::fswatch::until(log, || got(log).len() > i, 10.0).await;
    }
    pg.settled().await?;
    let typed = got(log);
    info.insert("typed".into(), json!(typed));
    info.insert("box_after_typing".into(), json!(bx.value().await?));
    r.push(("typed_once", typed == TYPED));
    r.push(("box_empty_after_typing", info["box_after_typing"] == json!("")));
    info.insert("attrs".into(), json!([bx.attr("writingsuggestions").await?, bx.attr("autocomplete").await?]));
    r.push(("text_services_off", info["attrs"] == json!(["false", "off"])));
    let n = got(log).len();
    for h in ["SEV", "SEVEN", COMMIT] {
        pg.cdp("Input.imeSetComposition", json!({"text": h, "selectionStart": h.len(), "selectionEnd": h.len()})).await?;
    }
    pg.cdp("Input.insertText", json!({"text": COMMIT})).await?;
    fantastic_e2e::fswatch::until(log, || got(log).len() >= n + COMMIT.len(), 10.0).await;
    pg.settled().await?;
    let all = got(log);
    let committed = all.get(n..).unwrap_or("").to_string();
    info.insert("box_after_commit".into(), json!(bx.value().await?));
    r.push(("commit_once", committed == COMMIT));
    info.insert("committed".into(), json!(committed));
    r.push(("box_empty_after_commit", info["box_after_commit"] == json!("")));
    shell_controls(rig, &pg, r, info).await?;
    info.insert("page_errors".into(), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home()?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("rec.py"), format!("{}{REC_BODY}", raw_tty_py()))?;
    std::fs::write(rig.proj.join("mark.sh"), MARK_SH)?;
    let log = rig.proj.join("keys.log");
    let mut r: Vec<(&'static str, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "rec.py", [40, 40, 600, 300]);
        rig.init(&[cell, shell_cell()], &[], false).await?;
        info.insert("start".into(), rig.start_term(CELL, &argv).await?);
        drive(&mut rig, &log, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let note = if ok {
        "typed and committed text reach the program once; the box stays empty".to_string()
    } else {
        format!("failed: {} · {}", r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect::<Vec<_>>().join(", "), Value::Object(info.clone()))
    };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guest_logs_what_it_reads() {
        assert!(REC_BODY.contains("keys.log"));
    }
}
