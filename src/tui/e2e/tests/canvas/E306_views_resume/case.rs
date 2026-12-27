//! E306 views_resume (#1251): a terminal, a file tree, a file's preview and the agents list each
//! show what changed while the page could not hear of it. A case of E155's Renderers group (#925).
//!
//! Why whole product: the page's socket, the kernel's events, a PTY's output and the disk's changes meet a view's own re-read only in a real page over a real host.
//!
//! The three cells are made by the page's `create` in the case: a terminal (an exec agent, its
//! shell started on a PTY), a folder view of the project and a file view of one file in it. For
//! each cell [`resume::resumes`] plays four changes made from outside the page, each one more
//! than the view showed before:
//! * live, with the page listening;
//! * r1 while the page's socket is down: shown once the socket is back;
//! * r2 while the page is deaf to events: shown once it is told events were dropped;
//! * r3 while the cell is closed (the canvas's `hide`): shown when the cell is shown again.
//!
//! A change is, for the terminal, a line its shell prints (written to its PTY by the exec
//! agent's `write`); for the tree, a file made in the project's folder; for the preview, its
//! file written again.
//!
//! The agents list in the sidebar's column is no cell, and its part of the sidebar stays mounted
//! when hidden, so it has r1 and r2 alone: an agent made on the canvas while the socket is down,
//! and one made while the page is deaf, each get their row.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::resume;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::truthy;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const CANVAS: &str = "canvas_root";
const TERM: &str = "e306_term";
const TREE: &str = "e306_tree";
const FILE: &str = "e306_file";
/// The file the preview shows.
const SHOWN: &str = "e306_shown.txt";
const FILE_VERBS: [&str; 6] = [
    "list",
    "read",
    "watch_path",
    "unwatch_path",
    "watch",
    "read_stream",
];

/// A file_bridge view agent over the project's `files` (`view: folder|file`), as the page makes one.
fn view(id: &str, kind: &str, path: &str, at: [i64; 4]) -> Value {
    json!({"id": id, "handler_module": "file_bridge.tools", "view": kind, "bridge": "files", "path": path, "display_name": id,
           "can": {"files": {"call": FILE_VERBS}}, "x": at[0], "y": at[1], "w": at[2], "h": at[3]})
}

/// The file the tree gets at change `n`.
fn made_file(n: usize) -> String {
    format!("e306_made_{n}.txt")
}

/// What the preview's file holds after change `n`.
fn version(n: usize) -> String {
    format!("e306 version {n}")
}

/// What the terminal's shell prints at change `n`: the command's text never holds it whole.
fn mark(n: usize) -> String {
    format!("e306-mark-{n}")
}

/// The agent made at change `n` of the agents list.
fn agent(n: usize) -> String {
    format!("e306_agent_{n}")
}

/// The terminal's running PTY job.
async fn shell_job(rig: &Rig) -> Result<Value> {
    let st = rig.cell_call(TERM, json!({"type": "status"})).await?;
    st["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|j| truthy(&j["pty"]) && j["status"] == "running")
        .map(|j| j["job_id"].clone())
        .ok_or_else(|| format!("{TERM}: no running shell: {st}").into())
}

/// r1 and r2 of the agents list: a file view made far off on the canvas is the agent that comes.
async fn agents_list(
    rig: &Rig,
    pg: &Page,
    made: &mut Vec<(String, String, String)>,
) -> Result<(bool, bool)> {
    let ui = Ui::new(pg);
    let list = ui.agents_list();
    list.set_full(true).await?;
    let come = |n: usize| {
        view(
            &agent(n),
            "file",
            SHOWN,
            [4000 + 600 * n as i64, 4000, 480, 320],
        )
    };
    made.push(reset::create(rig, CANVAS, &come(1)).await?);
    if !pg.until_fn(30.0, || listed(pg, 1)).await? {
        return Err("the agents list never drew an agent made live".into());
    }
    resume::cut(pg).await?;
    made.push(reset::create(rig, CANVAS, &come(2)).await?);
    let while_down = resume::down(pg).await?;
    let came = resume::back(pg, 60.0).await?;
    let reconnect = while_down && came && pg.until_fn(15.0, || listed(pg, 2)).await?;
    resume::deafen(pg).await?;
    made.push(reset::create(rig, CANVAS, &come(3)).await?);
    let unseen = !pg.until_fn(0.9, || listed(pg, 3)).await?;
    resume::notice(pg).await?;
    let dropped = unseen && pg.until_fn(15.0, || listed(pg, 3)).await?;
    Ok((reconnect, dropped))
}

/// Whether the agents list has the row of the agent made at change `n`.
async fn listed(pg: &Page, n: usize) -> Result<bool> {
    Ok(Ui::new(pg).agents_list().rows().await?.contains(&agent(n)))
}

async fn body(
    rig: &Rig,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
    made: &mut Vec<(String, String, String)>,
) -> Result<()> {
    let ui = Ui::new(pg);
    let (term, tree) = (ui.terminal(TERM), ui.tree(TREE));
    let drawn = ui
        .until(40.0, || async {
            Ok(term.present().await?
                && tree.lists(SHOWN).await?
                && ui
                    .preview_text(FILE)
                    .await?
                    .is_some_and(|t| t.contains(&version(0))))
        })
        .await?;
    r.set(
        "E306: 0 the terminal, the tree and the preview are drawn",
        drawn,
    );
    let job = shell_job(rig).await?;
    // the terminal: a line its shell prints
    let found = resume::resumes(
        rig,
        pg,
        CANVAS,
        TERM,
        |n| {
            let job = job.clone();
            async move {
                // the shell joins the two halves: the line it prints is in no line it was sent
                let got = rig.cell_call(TERM, json!({"type": "write", "job_id": job, "data": format!("echo e306-\"\"mark-{n}\r")})).await?;
                match got.get("error") {
                    Some(e) => Err(format!("{TERM} write: {e}").into()),
                    None => Ok(()),
                }
            }
        },
        |n| async move { Ok(Ui::new(pg).terminal(TERM).text(None).await?.is_some_and(|t| t.contains(&mark(n)))) },
    )
    .await?;
    for (name, ok) in found.named("E306: terminal r", "the terminal") {
        r.set(&name, ok);
    }
    // the tree: a file made in the folder it lists
    let found = resume::resumes(
        rig,
        pg,
        CANVAS,
        TREE,
        |n| async move { Ok(std::fs::write(rig.proj.join(made_file(n)), "x")?) },
        |n| async move { Ui::new(pg).tree(TREE).lists(&made_file(n)).await },
    )
    .await?;
    for (name, ok) in found.named("E306: tree r", "the file tree") {
        r.set(&name, ok);
    }
    // the preview: its file written again
    let found = resume::resumes(
        rig,
        pg,
        CANVAS,
        FILE,
        |n| async move { Ok(std::fs::write(rig.proj.join(SHOWN), version(n))?) },
        |n| async move {
            Ok(Ui::new(pg)
                .preview_text(FILE)
                .await?
                .is_some_and(|t| t.contains(&version(n))))
        },
    )
    .await?;
    for (name, ok) in found.named("E306: preview r", "the file's preview") {
        r.set(&name, ok);
    }
    let (reconnect, dropped) = agents_list(rig, pg, made).await?;
    r.set("E306: agents list r1 the page's socket dropped and came back: the list shows the agent made while it was down", reconnect);
    r.set(
        "E306: agents list r2 the server dropped events: the list shows the agent made meanwhile",
        dropped,
    );
    let errs = page_errors(&pg.logs());
    r.set("E306: 5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

/// The case: the preview's file written, the three cells made by the page's `create` (named in
/// `made` for the group's reset), the shell started, then the page at 1700 x 1000, closed with
/// its storage cleared ([`reset::clear_page`]).
pub async fn case(
    rig: &mut Rig,
    r: &mut Checks,
    info: &mut Map<String, Value>,
    made: &mut Vec<(String, String, String)>,
) -> Result<()> {
    std::fs::write(rig.proj.join(SHOWN), version(0))?;
    let term = json!({"id": TERM, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "x": 40, "y": 40, "w": 560, "h": 360});
    for rec in [
        term,
        view(TREE, "folder", ".", [640, 40, 320, 420]),
        view(FILE, "file", SHOWN, [1000, 40, 420, 300]),
    ] {
        made.push(reset::create(rig, CANVAS, &rec).await?);
    }
    let st = rig
        .cell_call(
            TERM,
            json!({"type": "start", "pty": {"cols": 80, "rows": 24}}),
        )
        .await?;
    if let Some(e) = st.get("error") {
        return Err(format!("{TERM}: no shell: {e}").into());
    }
    let rp = rig.page(1700, 1000, &[]).await?;
    let res = body(rig, &rp, r, info, made).await;
    reset::clear_page(rig, rp).await?;
    for n in 1..=4 {
        let _ = std::fs::remove_file(rig.proj.join(made_file(n)));
    }
    let _ = std::fs::remove_file(rig.proj.join(SHOWN));
    res
}
