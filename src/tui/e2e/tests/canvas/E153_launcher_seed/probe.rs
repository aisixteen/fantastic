//! E153 launcher_seed — #555: the LAUNCHER seeds a fresh state folder, then the kernel starts.
//!
//! Why whole product: the real launcher seeds a fresh state folder in every kernel-starting mode and writes nothing on a one-shot command, checked on the folder and the lock.
//!
//! a) each kernel-starting mode (`--headless`, `canvas`, `mcp`) started in a fresh folder: the stock tree
//!    is there and the kernel holds the lock.
//! b) a one-shot command (no argument and no terminal, `send`, a refused command line)
//!    writes nothing: no `.fantastic` in the folder.
//! c) the test-only embedder (`examples/embedder.rs`: the launcher plus ONE extra blueprint, public API
//!    only), `--headless --statedir <far> --workdir <work>` run from another folder: the stock tree and the
//!    embedder's record are in the state folder and in the kernel's live `list_agents`; nothing is
//!    written in the cwd or the work folder (the check fails when the blueprint pass is skipped or the seed
//!    goes to the cwd).

use fantastic_e2e::browser::canvas::tail_of;
use fantastic_e2e::browser::host_proc::Proc;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::host::free_port;
use fantastic_e2e::mcp::client::exit_code;
use fantastic_e2e::oslayer::has_all;
use fantastic_e2e::mcp::session::result_of;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "launcher_seed", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The stock tree's records, under the state folder.
const STOCK: [&str; 5] = [
    "agents/user/agent.yaml",
    "agents/user/agents/exec/agent.yaml",
    "agents/user/agents/files/agent.yaml",
    "agents/user/agents/store/agent.yaml",
    "agents/user/agents/memory/agent.yaml",
];
const EXTRA: &str = "agents/user/agents/embedder_store/agent.yaml";
/// The page-loader records the thin client dropped: the stock tree has none.
const GONE: [&str; 2] = ["web_loader", "canvas_garage_loader"];

/// Whether no record under `state` is one of [`GONE`] (by its folder's name).
fn no_loaders(state: &Path) -> bool {
    fantastic_e2e::oslayer::walk(state)
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "agent.yaml"))
        .all(|p| !p.parent().and_then(Path::file_name).is_some_and(|n| GONE.iter().any(|g| n == *g)))
}

fn fresh(rig: &Rig, name: &str) -> Result<PathBuf> {
    let d = rig.art.join(name);
    std::fs::create_dir(&d)?;
    Ok(d)
}

fn start(rig: &Rig, binary: &Path, argv: &[String], cwd: &Path, log: &Path) -> Result<Proc> {
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let err = out.try_clone()?;
    let mut cmd = Command::new(binary);
    cmd.args(argv).current_dir(cwd).envs(rig.env()).stdin(Stdio::piped()).stdout(out).stderr(err);
    Proc::spawn(&mut cmd)
}

/// Until `pred` holds, or `proc` has exited (then its last word), at most `secs`.
async fn until(root: &std::path::Path, mut pred: impl FnMut() -> bool, secs: f64, proc: &mut Proc) -> bool {
    // the file system's own events and the child's exit are the two wakes; `secs` is the guard
    let w = fantastic_e2e::fswatch::Watch::tree(root);
    let end = Instant::now() + Duration::from_secs_f64(secs);
    loop {
        if pred() {
            return true;
        }
        if proc.exited().is_some() {
            return pred();
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        tokio::select! {
            _ = w.event() => {}
            _ = proc.exit() => {}
            _ = tokio::time::sleep(left) => {}
        }
    }
}

/// A one-shot run to its end: its exit code and its stdout, within `secs`.
async fn one_shot(rig: &Rig, binary: &Path, argv: &[String], cwd: &Path, secs: f64) -> Result<(i32, String, String)> {
    let mut cmd = tokio::process::Command::new(binary);
    cmd.args(argv).current_dir(cwd).envs(rig.env()).stdin(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs_f64(secs), cmd.output()).await.map_err(|_| "a one-shot command ran out of time")??;
    Ok((exit_code(out.status), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let binary = rig.binary.clone();
    // a) each kernel-starting mode seeds a fresh folder
    let modes: Vec<(&str, Vec<String>)> = vec![
        ("headless", vec!["--headless".into()]),
        ("canvas", vec!["canvas".into(), "--port".into(), free_port()?.to_string()]),
        ("mcp", vec!["mcp".into()]),
    ];
    for (kind, argv) in modes {
        let cwd = fresh(rig, &format!("mode_{kind}"))?;
        let mut proc = start(rig, &binary, &argv, &cwd, &rig.art.join(format!("mode_{kind}.log")))?;
        let state = cwd.join(".fantastic");
        let seeded = until(&state, || has_all(&state, &STOCK) && state.join("lock.yaml").is_file(), 60.0, &mut proc).await && no_loaders(&state);
        proc.stop().await;
        r.set(&format!("a {kind}: a fresh folder gets the stock tree, written by the launcher, and the kernel runs on it"), seeded);
    }
    // b) a one-shot writes nothing
    let send = json!({"target": "kernel", "payload": {"type": "reflect"}}).to_string();
    let one_shots: Vec<(&str, Vec<String>, Option<i32>)> = vec![
        ("no argument and no terminal", vec![], Some(0)),
        ("send", vec!["send".into(), send], Some(1)),
        ("a refused mcp line", vec!["mcp".into(), "--can-call".into(), "files".into()], Some(2)),
        ("an unknown command", vec!["bogus".into()], Some(2)),
    ];
    for (name, argv, code) in one_shots {
        let cwd = fresh(rig, &format!("one_{}", name.replace(' ', "_")))?;
        let (rc, stdout, _) = one_shot(rig, &binary, &argv, &cwd, 120.0).await?;
        info.insert(format!("one-shot {name}"), json!(rc));
        let mut ok = !cwd.join(".fantastic").exists() && code.is_none_or(|c| rc == c);
        if name == "no argument and no terminal" {
            ok = ok && !stdout.trim().is_empty();
        }
        r.set(&format!("b {name}: writes nothing to a fresh folder"), ok);
    }
    // c) the embedder: its blueprint, the far state folder, the work folder
    let example = rig.example.clone().ok_or("no embedder was built")?;
    let (cwd, work) = (fresh(rig, "emb_cwd")?, fresh(rig, "emb_work")?);
    let state = rig.art.join("emb_far").join("state");
    std::fs::create_dir(state.parent().ok_or("a parent")?)?;
    let argv: Vec<String> = ["--headless", "--statedir", &state.to_string_lossy(), "--workdir", &work.to_string_lossy()].iter().map(|s| (*s).to_string()).collect();
    let mut proc = start(rig, &example, &argv, &cwd, &rig.art.join("embedder.log"))?;
    let res: Result<()> = async {
        let want: Vec<&str> = STOCK.iter().copied().chain([EXTRA]).collect();
        let seeded = until(&state, || has_all(&state, &want) && state.join("lock.yaml").is_file(), 60.0, &mut proc).await;
        // the MCP channel is a socket in this user's channel folder: its creation there is the event
        let folder = fantastic_e2e::mcp::session::channel_watch(&state)?;
        let up = seeded && until(&folder, || fantastic_e2e::mcp::session::channel(&state, "mcp.sock").exists(), 60.0, &mut proc).await;
        r.set("c1 the stock tree and the embedder's record are in the state folder; the kernel runs on it", up);
        let mut listed: Vec<String> = Vec::new();
        if up {
            // `send --statedir` acks (#795): its exit code says the call was accepted
            let list = json!({"target": "kernel_state", "payload": {"type": "reflect", "tree": "ids"}}).to_string();
            let sargv: Vec<String> = ["send", "--statedir", &state.to_string_lossy(), &list].iter().map(|s| (*s).to_string()).collect();
            let (rc, so, se) = one_shot(rig, &example, &sargv, &cwd, 60.0).await?;
            info.insert("send ack".into(), json!(tail_of(&format!("{so}{se}"), 400)));
            r.set("c2a send --statedir is accepted by the embedder's kernel", rc == 0);
            // the result: the session's settle notification
            let got = result_of(&state, "kernel_state", json!({"type": "reflect", "tree": "ids"}), 60.0).await;
            // `list_agents` is folded into `reflect tree=ids`: the flat id index of the root's tree
            match got["tree"].as_array() {
                Some(a) => {
                    let mut ids: Vec<String> = a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
                    ids.sort();
                    listed = ids;
                }
                None => {
                    info.insert("send".into(), got);
                }
            }
        }
        info.insert("agents".into(), json!(listed));
        let have: BTreeSet<&str> = listed.iter().map(String::as_str).collect();
        r.set("c2 the live list_agents holds the stock agents and the embedder's", ["files", "exec", "store", "memory", "embedder_store"].iter().all(|a| have.contains(a)));
        Ok(())
    }
    .await;
    proc.stop().await;
    res?;
    r.set("c3 no .fantastic in the cwd or the work folder", !cwd.join(".fantastic").exists() && !work.join(".fantastic").exists());
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], Some("embedder")).await?;
    rig.make_home(None, "plug")?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    run(&mut rig, &mut r, &mut info).await?;
    rig.summary.insert("checks".into(), r.to_value());
    rig.summary.insert("info".into(), Value::Object(info));
    Ok(rig.finish(r.all(), &r.note_all()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stock_tree_and_the_extra_record_are_distinct_paths() {
        assert!(!STOCK.contains(&EXTRA));
        assert_eq!(STOCK.len(), 5);
    }

    #[test]
    fn has_all_wants_every_file() {
        let d = fantastic_e2e::oslayer::mkdtemp("e153-").unwrap();
        std::fs::write(d.join("a"), "").unwrap();
        assert!(has_all(&d, &["a"]));
        assert!(!has_all(&d, &["a", "b"]));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_loader_record_anywhere_in_the_tree_is_seen() {
        let d = fantastic_e2e::oslayer::mkdtemp("e153-loaders-").unwrap();
        std::fs::create_dir_all(d.join("agents/user/agents/files")).unwrap();
        std::fs::write(d.join("agents/user/agents/files/agent.yaml"), "id: files\n").unwrap();
        assert!(no_loaders(&d));
        std::fs::create_dir_all(d.join("agents/user/agents/canvas_root/agents/web_loader")).unwrap();
        std::fs::write(d.join("agents/user/agents/canvas_root/agents/web_loader/agent.yaml"), "id: web_loader\n").unwrap();
        assert!(!no_loaders(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
