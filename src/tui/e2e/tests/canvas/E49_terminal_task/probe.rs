//! E49 terminal_task — a real task through the canvas terminal.
//!
//! Why whole product: a real model types a task into an xterm in a real browser and the answer is read from the terminal.

use fantastic_e2e::browser::rig::{ask_seeded, Rig, DEFAULT_SIZE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

/// The terminal beside the AI: an exec agent on the canvas. Its programs get PATH and HOME and
/// nothing else of the runner's environment: a real model types in it (#1286).
const TERM: &str = "term";

pub const PROBE: Probe = Probe { id: "terminal_task", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// `(?<!\d)3(?!\d)|three` (ignoring case) and `"third"` in the lowered text.
fn names_the_commits(said: &str) -> bool {
    let low = said.to_lowercase();
    let b = low.as_bytes();
    let three_digit = low.match_indices('3').any(|(i, _)| (i == 0 || !b[i - 1].is_ascii_digit()) && b.get(i + 1).is_none_or(|c| !c.is_ascii_digit()));
    (three_digit || low.contains("three")) && low.contains("third")
}

async fn git(proj: &std::path::Path, args: &[&str]) -> Result<()> {
    let run = tokio::process::Command::new("git").args(args).current_dir(proj).kill_on_drop(true).output();
    let out = tokio::time::timeout(std::time::Duration::from_secs(60), run).await.map_err(|_| format!("git {} did not return in 60 s", args.join(" ")))??;
    if !out.status.success() {
        return Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

async fn drive(rig: &mut Rig) -> Result<String> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let ui = Ui::new(&rp);
    ui.until(20.0, || async { Ok(ui.canvas().terminals().await?.iter().any(|id| id == TERM)) }).await?;
    // the shell's prompt is text in the terminal's buffer: the shell reads keys once it is drawn
    ui.until(20.0, || async { Ok(ui.terminal(TERM).first_line().await?.is_some_and(|l| !l.is_empty())) }).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask_seeded(
        &rp,
        "Use the terminal next to you: how many commits does this repo have, and what is the last commit message?",
        total,
        quiet,
    )
    .await?;
    rig.close_page(rp).await?;
    Ok(said)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    rig.make_home()?;

    let term = json!({"id": TERM, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["PATH", "HOME"], "allowed": [".*"],
        "x": 760, "y": 300, "w": 560, "h": 360});
    rig.init_with_chat((250, 300), &json!({TERM: {"call": ["*"]}}), &[term], &[]).await?;
    git(&rig.proj, &["init", "-q"]).await?;
    git(&rig.proj, &["config", "user.email", "t@t"]).await?;
    git(&rig.proj, &["config", "user.name", "t"]).await?;
    std::fs::write(rig.proj.join(".gitignore"), ".fantastic/\n")?;
    for (i, msg) in ["first: start", "second: add notes", "third: add readme"].iter().enumerate() {
        std::fs::write(rig.proj.join(format!("f{i}.txt")), msg)?;
        git(&rig.proj, &["add", "-A"]).await?;
        git(&rig.proj, &["commit", "-q", "-m", msg]).await?;
    }

    rig.start_term(TERM, &["/bin/sh".to_string(), "-i".to_string()]).await?;
    let res = drive(&mut rig).await;
    rig.stop().await;
    let said = res?;
    rig.summary.insert("answer".into(), json!(said));
    println!("answer: {}", said.chars().take(400).collect::<String>());
    let ok = names_the_commits(&said);
    Ok(rig.finish(ok, &format!("3 commits and 'third: add readme' named: {}", py_bool(ok))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_commits_and_the_third_message() {
        assert!(names_the_commits("There are 3 commits; the last is third: add readme"));
        assert!(names_the_commits("Three commits, last: Third: add readme"));
        assert!(!names_the_commits("13 commits, last: third"));
        assert!(!names_the_commits("3 commits, last: second"));
    }
}
