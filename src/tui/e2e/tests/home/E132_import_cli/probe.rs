//! E132 import_cli — `fantastic import` from a shell (#269).
//!
//! The real binary, `cwd` the project of a running `fantastic canvas` (the command is attach-only):
//!
//! a) in another, empty folder (no kernel): exit 1, `no kernel runs in this directory`, and
//!    nothing started (no `.fantastic` made);
//! b) no `--parent`: exit 2 and the usage;
//! c) off a terminal, no `--approve`: stdout has `would create 3 agents:`, `reaches`, `ports:`
//!    and `no code`; exit 0; the agent count unchanged;
//! d) on a pty (skipped on Windows), no `--approve`: `approve? [y/N]` is asked; `n` creates
//!    nothing; `y` prints `imported 3:` with the new ids, and the agents exist;
//! e) `--bind @memory=memory2 --approve` imports and names its ids; a second run gives the next
//!    ones; the agents are under the parent;
//! f) a refusal prints `refused (unbound_ports): … pass bind` and exits 1; a folder with code is
//!    `refused (code_not_allowed)` until `--allow-code`.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/home/E132_import_cli`.

use fantastic_e2e::browser::blueprint::{agent_ids, record, world, write_blueprint, write_team, PARENT, PLAIN, STORE};
use fantastic_e2e::browser::home_native::{cli, ids_in, on_terminal};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

pub const PROBE: Probe = Probe { id: "import_cli", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

fn bind() -> Vec<String> {
    vec!["--bind".to_string(), format!("@memory={STORE}")]
}

/// `args` then the extra words, as `&str`s.
fn argv<'a>(base: &[&'a str], extra: &'a [String]) -> Vec<&'a str> {
    base.iter().copied().chain(extra.iter().map(String::as_str)).collect()
}

/// Any of `ids` has the import's parent (the records are read only while none has).
async fn any_under(rig: &Rig, ids: &[String]) -> bool {
    for i in ids {
        if record(rig, i, 10.0).await["parent_id"] == PARENT {
            return true;
        }
    }
    false
}

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

fn set(v: &[String]) -> BTreeSet<&str> {
    v.iter().map(String::as_str).collect()
}

async fn drive(rig: &mut Rig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let b = bind();
    // a) no kernel runs here
    let nowhere = rig.art.join("nowhere");
    std::fs::create_dir_all(&nowhere)?;
    let p = cli(rig, &["bp", "--parent", PARENT], Some(&nowhere)).await?;
    info.insert("no_kernel".into(), p.info());
    put(r, "a1 no kernel: exit 1 and says so", p.code == 1 && p.stderr.contains("no kernel runs in this directory"));
    put(r, "a2 it started nothing", !nowhere.join(".fantastic").exists());

    std::fs::create_dir_all(&rig.proj)?;
    rig.start().await?;
    world(rig).await?;
    write_team(rig, "bp")?;
    let before = agent_ids(rig).await;

    // b) a bad command line
    let p = cli(rig, &["bp"], None).await?;
    info.insert("bad_line".into(), json!([p.code, p.stderr]));
    put(r, "b1 no --parent: exit 2 and the usage", p.code == 2 && p.stderr.contains("--parent") && p.stderr.contains("usage: fantastic import"));
    put(r, "b2 nothing was created", agent_ids(rig).await == before);

    // c) a preview off a terminal
    let p = cli(rig, &argv(&["bp", "--parent", PARENT], &b), None).await?;
    info.insert("preview".into(), p.info());
    put(r, "c1 the preview exits 0", p.code == 0);
    put(
        r,
        "c2 it lists the agents, what they reach, the ports and the code",
        p.stdout.contains("would create 3 agents:") && p.stdout.contains("reaches") && p.stdout.contains(&format!("ports: @memory = {STORE}")) && p.stdout.contains("no code"),
    );
    put(r, "c3 it asked nothing and created nothing", !p.stdout.contains("approve?") && agent_ids(rig).await == before);

    // d) on a terminal: the question
    if cfg!(windows) {
        put(r, "d skipped: no pty on Windows", true);
        info.insert("d".into(), json!("skipped: a pseudo-terminal needs a POSIX system"));
    } else {
        let (code, out, asked) = on_terminal(rig, "n", &argv(&["bp", "--parent", PARENT], &b)).await?;
        info.insert("pty_no".into(), json!([code, out]));
        put(r, "d1 on a terminal it asks approve? [y/N]", asked && out.contains("would create 3 agents:"));
        put(r, "d2 n exits 0 and creates nothing", code == 0 && !out.contains("imported") && agent_ids(rig).await == before);
        let (code, out, asked) = on_terminal(rig, "y", &argv(&["bp", "--parent", PARENT], &b)).await?;
        info.insert("pty_yes".into(), json!([code, out]));
        let got = ids_in(&out.replace('\r', ""));
        put(r, "d3 y imports and prints the new ids", asked && code == 0 && got.len() == 3 && {
            let now = agent_ids(rig).await;
            got.iter().all(|g| now.contains(g))
        });
        put(
            r,
            "d4 the ids are fresh _1 copies under the parent",
            set(&got) == BTreeSet::from(["squad_1", "lead_1", "scout_1"]) && record(rig, "squad_1", 10.0).await["parent_id"] == PARENT,
        );
    }

    // e) --bind … --approve
    let n = agent_ids(rig).await.len();
    let p = cli(rig, &argv(&["bp", "--parent", PARENT], &[b.clone(), vec!["--approve".to_string()]].concat()), None).await?;
    info.insert("approved".into(), p.info());
    let got = ids_in(&p.stdout);
    put(r, "e1 --approve imports and names the ids", p.code == 0 && got.len() == 3 && p.stdout.starts_with("imported 3:"));
    let now = agent_ids(rig).await;
    put(r, "e2 the agents exist under the parent", now.len() == n + 3 && got.iter().all(|g| now.contains(g)) && any_under(rig, &got).await);
    let p2 = cli(rig, &argv(&["bp", "--parent", PARENT], &[b.clone(), vec!["--approve".to_string()]].concat()), None).await?;
    let got2 = ids_in(&p2.stdout);
    info.insert("approved_again".into(), json!([p2.code, p2.stdout]));
    put(r, "e3 a second run gives other ids", p2.code == 0 && got2.len() == 3 && set(&got).is_disjoint(&set(&got2)));

    // f) refusals
    let n = agent_ids(rig).await;
    let p = cli(rig, &["bp", "--parent", PARENT, "--approve"], None).await?;
    info.insert("unbound".into(), json!([p.code, p.stdout]));
    put(r, "f1 an unbound port: refused, exit 1, pass bind", p.code == 1 && p.stdout.contains("refused (unbound_ports):") && p.stdout.contains("pass bind"));
    write_blueprint(rig, "withfile", "agents:\n  - id: x\n    handler_module: ram_store.tools\n", &[("x/tools.py", "def hello():\n    return 1\n")])?;
    let p = cli(rig, &["withfile", "--parent", PARENT, "--approve"], None).await?;
    info.insert("code".into(), json!([p.code, p.stdout]));
    put(r, "f2 code without --allow-code: refused, exit 1", p.code == 1 && p.stdout.contains("refused (code_not_allowed):") && p.stdout.contains("allow_code: true"));
    put(r, "f3 nothing was created", agent_ids(rig).await == n);
    let p = cli(rig, &["withfile", "--parent", PARENT, "--allow-code", "--approve"], None).await?;
    info.insert("code_allowed".into(), json!([p.code, p.stdout]));
    put(r, "f4 --allow-code lets it in", p.code == 0 && p.stdout.starts_with("imported 1:") && agent_ids(rig).await.iter().any(|i| i == "x_1"));
    write_blueprint(rig, "plain", PLAIN, &[])?;
    let p = cli(rig, &["plain", "--parent", "no_such_agent", "--approve"], None).await?;
    put(r, "f5 a parent that does not exist: refused, exit 1", p.code == 1 && p.stdout.contains("refused (not_found):"));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let res = drive(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    println!("{}", cut(&serde_json::to_string_pretty(&info)?, 4000));
    let note = format!("{}/{} pass{}", r.len() - failed.len(), r.len(), if failed.is_empty() { String::new() } else { format!(" — failed: {}", failed.join("; ")) });
    Ok(rig.finish(!r.is_empty() && failed.is_empty(), &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bind_flag_names_the_port_and_the_store() {
        assert_eq!(bind(), vec!["--bind", "@memory=memory2"]);
        let b = bind();
        assert_eq!(argv(&["bp", "--parent", "p"], &b), vec!["bp", "--parent", "p", "--bind", "@memory=memory2"]);
    }

    #[test]
    fn two_id_lists_are_compared_as_sets() {
        let (a, b) = (vec!["x".to_string(), "y".to_string()], vec!["z".to_string()]);
        assert!(set(&a).is_disjoint(&set(&b)));
        assert!(!set(&a).is_disjoint(&set(&a)));
    }
}
