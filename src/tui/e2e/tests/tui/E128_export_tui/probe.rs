//! tui/export_tui — the TUI's `/export <path>` command (#268). NO MODEL.
//!
//! The real `fantastic` TUI in a pseudo-terminal (the `screenshot` rig,
//! `src/tui/e2e/screenshot.rs`) over a project whose `.fantastic` holds the seeded
//! team (`lead` > `mid` > `leaf`, written the way the product stores agents, under
//! `user`).
//!
//! a) the tree lists `lead`; the keys select it; `/export out/tui` + Enter writes
//!    `out/tui` — a blueprint folder (nested, ports, no key / runtime field / row
//!    text); the composer is emptied and the screen shows no refusal (the TUI notes
//!    only refusals);
//! b) `/export ../x` shows "export: path may not hold `..`" and no `../x` folder exists;
//! c) `/export` with no path shows its usage and writes nothing.
//!
//! No PTY (Windows): the test skips.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::tui::export::{check_folder, team_agents, FOLDER, OUTSIDE, TEAM};
use fantastic_e2e::tui::project::{left_rows, Project};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "export_tui", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The team sits under `user` in the TUI's own tree.
const PARENT: &str = "agents/user";

fn frame<'a>(m: &'a std::collections::BTreeMap<String, String>, k: &str) -> &'a str {
    m.get(k).map_or("", String::as_str)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut p = Project::new(&ctx.repo, "export_tui")?;
    if cfg!(windows) {
        return Ok(Outcome::Skip("no pseudo-terminal harness on Windows".into()));
    }
    p.build().await?;
    let shot = p.harness().await?;
    p.make_home()?;
    std::fs::create_dir_all(&p.proj)?;
    std::fs::create_dir(p.proj.join("out"))?;
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info = serde_json::Map::new();
    // a first boot makes the project's .fantastic; the team is seeded after it
    let first = p.play(&shot, "boot", "until 30000 user\nshot boot\n").await?;
    r.push(("0 the TUI boots over the project".into(), first.contains_key("boot") && p.proj.join(".fantastic/agents/user").is_dir()));
    for (parent, rec) in team_agents(None, None) {
        // the team's own folder is `lead`'s: `team_agents` places it for the canvas; here it sits under `user`
        p.seed_host_agent(&parent.replacen(FOLDER, PARENT, 1), &rec)?;
    }
    let tree = p.play(&shot, "tree", "until 30000 lead\nshot tree\n").await?;
    let rows = left_rows(frame(&tree, "tree"));
    let lead = Regex::new(r"\blead\b")?;
    let idx: i64 = rows.iter().position(|row| lead.is_match(row)).map_or(-1, |i| i as i64);
    info.insert("tree_rows".into(), json!(rows));
    info.insert("lead_row".into(), json!(idx));
    r.push(("1 the tree lists lead".into(), idx > 0));
    let downs = vec!["key down"; idx.max(0) as usize].join("\n");
    let frames = p
        .play(&shot, "export", &format!("until 30000 lead\n{downs}\nkey enter\nwait 800\nshot selected\nkey tab\ntype /export out/tui\nkey enter\nwait 2500\nshot done\n"))
        .await?;
    let done = frame(&frames, "done");
    let keep: Vec<char> = done.chars().collect();
    info.insert("done".into(), json!(keep[keep.len().saturating_sub(2500)..].iter().collect::<String>()));
    let out = p.proj.join("out").join("tui");
    for (k, v) in check_folder(&out, &p.proj, TEAM, OUTSIDE, None) {
        r.push((format!("a folder: {k}"), v));
    }
    r.push(("a1 the selected agent is lead".into(), frame(&frames, "selected").contains("lead  ● open")));
    // the TUI notes only a refusal; a written export shows as the emptied composer (and the folder)
    r.push(("a2 the command was taken: the composer is empty and shows no refusal".into(), done.contains("Enter sends") && !done.contains("export:")));
    // b) a path with .. is refused on screen
    let bad = p
        .play(&shot, "dots", &format!("until 30000 lead\n{downs}\nkey enter\nwait 800\nkey tab\ntype /export ../x\nkey enter\nwait 1500\nshot bad\n"))
        .await?;
    r.push(("b1 the screen shows the refusal".into(), frame(&bad, "bad").contains("export: path may not hold `..`")));
    let parent = p.proj.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    r.push(("b2 and no ../x folder exists".into(), !parent.join("x").exists() && !p.proj.join("x").exists()));
    // c) no path: its usage
    let usage = p
        .play(&shot, "usage", &format!("until 30000 lead\n{downs}\nkey enter\nwait 800\nkey tab\ntype /export\nkey enter\nwait 1500\nshot usage\n"))
        .await?;
    r.push(("c1 no path shows the usage".into(), frame(&usage, "usage").contains("export: usage: /export <path>")));
    let mut left: Vec<String> = std::fs::read_dir(p.proj.join("out"))?.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    left.sort();
    r.push(("c2 and out holds only the one folder".into(), left == ["tui"]));
    p.summary.insert("checks".into(), json!(r.iter().cloned().collect::<std::collections::BTreeMap<_, _>>()));
    p.summary.insert("info".into(), serde_json::Value::Object(info.clone()));
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(info))?;
    println!("{}", text.chars().take(3000).collect::<String>());
    let bad_: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| k.as_str()).collect();
    let note = format!("{}/{} pass{}", r.len() - bad_.len(), r.len(), if bad_.is_empty() { String::new() } else { format!(" — failed: {}", bad_.join("; ")) });
    let ok = bad_.is_empty();
    p.finish(ok, &note);
    Ok(Outcome::of(ok, note))
}
