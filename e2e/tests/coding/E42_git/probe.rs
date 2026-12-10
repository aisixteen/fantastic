//! coding/git_ops — the model COMMITS with the git organ. LLM-driven.
//!
//! Why whole product: a real model commits with `git` behind an exec_bridge, scored on a real repository's log and working tree.
//!
//! One organ, precisely: `git` behind an exec_bridge allowlist. The fixture is a
//! real repo with one commit and an UNCOMMITTED working-tree change; the task is
//! to commit it. Scored on the REPO — the log carries the asked-for message, the
//! working tree ends clean — plus a transcript check that the git leg ran.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use std::path::Path;

pub const PROBE: Probe = Probe { id: "git_ops", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const XID: &str = "gitter";
const STORE: &str = "kernel_store";

const TASK: &str = "The command runner `gitter` runs `git` inside a repository that has one \
uncommitted change. Reflect `gitter` (its description names the commands it \
may run), then use it (start a job, poll \
{type:'status', job_id}, read output with {type:'tail', job_id}) to: see \
what changed, stage it, and \
commit it with the exact message 'update readings'. The repo's committer \
identity is already configured. When `git status` shows a clean tree, \
end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}.";

async fn git(repo: &Path, args: &[&str]) -> String {
    tokio::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_git_", &[XID, STORE, "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    // The fixture repo: one commit, then a dirty working tree.
    let repo = rig.path("repo");
    std::fs::create_dir_all(&repo)?;
    for args in [&["init"][..], &["config", "user.email", "e2e@test"], &["config", "user.name", "e2e"]] {
        git(&repo, args).await;
    }
    std::fs::write(repo.join("readings.txt"), "r1=10\n")?;
    git(&repo, &["add", "readings.txt"]).await;
    git(&repo, &["commit", "-m", "seed"]).await;
    std::fs::write(repo.join("readings.txt"), "r1=10\nr2=20\n")?; // UNCOMMITTED

    rig.file_agent(STORE, ".", None).await?;
    rig.exec_agent(XID, &repo.display().to_string(), &["git .*".into()], &lines::runs(&["git .*"], ""), None).await?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let (_, transcript) = rig
        .solo(bk, Solo { can: map(&[(XID, lines::all()), ("user", lines::all())]), record: map(&[]), task: TASK, client: "git" })
        .await?;
    let log = git(&repo, &["log", "--oneline"]).await;
    let status = git(&repo, &["status", "--porcelain"]).await;
    let checks = vec![
        check("the change is committed with the asked message", log.contains("update readings") && log.contains("seed")),
        check("the working tree is clean", status.trim().is_empty()),
        check("the git organ ran (the leg, not magic)", transcript.contains(XID) && transcript.contains("git")),
    ];
    Ok(verdict_of(&checks, "committed by the model, through the organ", "a git check failed"))
}
