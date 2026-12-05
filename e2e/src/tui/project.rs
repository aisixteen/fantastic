//! A PROJECT DIR and the rig over it: the world one TUI probe plays in (E128).
//!
//! The product binary (`fantastic-tui`, copied so another build cannot swap it
//! mid-run), a throwaway home, a project dir whose `.fantastic` a first boot makes and
//! the probe then seeds the way the product stores agents, and the PTY rig that plays
//! a script over it and hands back the frames it shot.
//!
//! ARTIFACTS stay NEAR, and are safe to wipe: every run writes under
//! `src/tui/e2e/runs/<stamp>/<test id>/` (gitignored) — the project dir, each script,
//! its output and frames, and a summary; `src/tui/e2e/wipe.sh` clears them.

use super::{cargo_lock_dir, frames_by_label, run_rig, E2E_TARGET};
use crate::mcp::disk::tail;
use crate::oslayer;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One test's world: its artifacts dir, its binary, its home, its project.
pub struct Project {
    repo: PathBuf,
    /// The artifacts dir of this run.
    pub art: PathBuf,
    /// The project dir the shell runs in.
    pub proj: PathBuf,
    /// The throwaway `FANTASTIC_HOME`.
    pub home: PathBuf,
    /// The private copy of the shell binary (after [`Project::build`]).
    pub binary: PathBuf,
    /// What the summary will hold.
    pub summary: Map<String, Value>,
}

impl Project {
    /// A fresh artifacts dir for test `id`.
    ///
    /// # Errors
    /// An unwritable runs dir.
    pub fn new(repo: &Path, id: &str) -> crate::Result<Self> {
        let stamp = std::env::var("CANVAS_E2E_STAMP").ok().filter(|s| !s.is_empty()).unwrap_or_else(oslayer::stamp);
        let art = repo.join("src").join("tui").join("e2e").join("runs").join(stamp).join(id);
        if art.exists() {
            std::fs::remove_dir_all(&art)?;
        }
        std::fs::create_dir_all(&art)?;
        let proj = art.join("proj");
        std::fs::create_dir(&proj)?;
        let mut summary = Map::new();
        summary.insert("id".into(), json!(id));
        Ok(Self {
            repo: repo.to_path_buf(),
            home: art.join("home"),
            binary: oslayer::exe(&art.join("fantastic")),
            art,
            proj,
            summary,
        })
    }

    /// Build the CLI (`FANTASTIC_BIN` names a prebuilt one) and copy it to `self.binary`.
    /// The build AND the copy under one lock: another test's build (other features)
    /// cannot land in between.
    ///
    /// # Errors
    /// A failed build or copy.
    pub async fn build(&self) -> crate::Result<()> {
        let (repo, dst) = (self.repo.clone(), self.binary.clone());
        tokio::task::spawn_blocking(move || -> crate::Result<()> {
            let _lock = cargo_lock_dir(&repo)?;
            let src = match std::env::var_os("FANTASTIC_BIN").filter(|p| !p.is_empty()) {
                Some(p) => PathBuf::from(p).canonicalize()?,
                None => {
                    cargo(&repo, &["build", "-p", "fantastic-tui"])?;
                    oslayer::exe(&repo.join(E2E_TARGET).join("debug").join("fantastic"))
                }
            };
            std::fs::copy(src, dst)?;
            Ok(())
        })
        .await?
    }

    /// The PTY rig binary: `FANTASTIC_SCREENSHOT`, or `FANTASTIC_TUI_RIG` (what
    /// `E2E_ARTIFACTS` sets, so a CI run builds nothing here), else built into the
    /// e2e target.
    ///
    /// # Errors
    /// A failed build.
    pub async fn harness(&self) -> crate::Result<PathBuf> {
        for var in ["FANTASTIC_SCREENSHOT", "FANTASTIC_TUI_RIG"] {
            if let Some(p) = std::env::var_os(var).filter(|p| !p.is_empty()) {
                let p = PathBuf::from(p);
                return Ok(p.canonicalize().unwrap_or(p));
            }
        }
        let repo = self.repo.clone();
        tokio::task::spawn_blocking(move || -> crate::Result<PathBuf> {
            let _lock = cargo_lock_dir(&repo)?;
            cargo(&repo, &["build", "--example", "screenshot", "-p", "fantastic-tui"])?;
            Ok(oslayer::exe(&repo.join(E2E_TARGET).join("debug").join("examples").join("screenshot")))
        })
        .await?
    }

    /// A throwaway `FANTASTIC_HOME` with no saved set-up (every level owner-only).
    ///
    /// # Errors
    /// The OS's refusal.
    pub fn make_home(&self) -> crate::Result<()> {
        oslayer::private_dirs(&self.home.join("user").join("setups").join("ai_agent"))?;
        oslayer::make_private(&self.home)?;
        Ok(())
    }

    /// Write a HOST agent record under `parent_path` (relative to `.fantastic`) —
    /// loaded at the next boot.
    ///
    /// # Errors
    /// An unwritable path.
    pub fn seed_host_agent(&self, parent_path: &str, rec: &Value) -> crate::Result<()> {
        let id = rec["id"].as_str().ok_or("a record has an id")?;
        let d = self.proj.join(".fantastic").join(parent_path).join("agents").join(id);
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("agent.yaml"), serde_yaml::to_string(rec)?)?;
        Ok(())
    }

    /// Run `script` in the PTY rig over the project: the frames it shot, by label.
    ///
    /// # Errors
    /// A rig that cannot run or outlasts its 180 s.
    pub async fn play(&self, rig: &Path, name: &str, script: &str) -> crate::Result<BTreeMap<String, String>> {
        let sf = self.art.join(format!("{name}.script"));
        std::fs::write(&sf, script)?;
        let out = self.art.join(format!("frames_{name}"));
        let env = vec![
            ("FT_CWD".to_string(), self.proj.display().to_string()),
            ("FT_ROWS".to_string(), "40".to_string()),
            ("FT_COLS".to_string(), "130".to_string()),
        ];
        let r = run_rig(rig, &self.binary, &sf, &out, &env, Duration::from_secs(180)).await?;
        std::fs::write(self.art.join(format!("{name}.out")), &r.out)?;
        Ok(frames_by_label(&out))
    }

    /// Record the summary; the probe returns its verdict itself.
    pub fn finish(&mut self, ok: bool, note: &str) {
        self.summary.insert("ok".into(), json!(ok));
        self.summary.insert("note".into(), json!(note));
        let text = serde_json::to_string_pretty(&Value::Object(self.summary.clone())).unwrap_or_default();
        let _ = std::fs::write(self.art.join("summary.json"), text);
        println!("artifacts: {}", self.art.display());
    }
}

/// `cargo <args>` in `src/`, into the e2e target dir.
fn cargo(repo: &Path, args: &[&str]) -> crate::Result<()> {
    let out = std::process::Command::new("cargo")
        .args(args)
        .current_dir(repo.join("src"))
        .env("CARGO_TARGET_DIR", repo.join(E2E_TARGET))
        .output()?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!("building the screenshot harness failed:\n{}", tail(&String::from_utf8_lossy(&out.stderr), 2000)).into())
}

/// The tree pane's rows, top to bottom: the agent list's column, after its border and
/// after the 9-column kernel list when the sidebar draws one first (#871).
#[must_use]
pub fn left_rows(frame: &str) -> Vec<String> {
    let re = Regex::new(r"^(?:│.{7}│)?│(.{26})│").expect("a fixed pattern");
    let mut rows = Vec::new();
    for ln in frame.lines().skip(2) {
        match re.captures(ln) {
            Some(c) => rows.push(c[1].to_string()),
            None => break,
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_pane_is_read_down_to_its_end() {
        let frame = format!(
            "top\n╭─╮\n│{:<26}│ right\n│{:<26}│ right\nnot a pane row\n│{:<26}│ never",
            " ▾ user", "   lead  ●", "x"
        );
        let rows = left_rows(&frame);
        assert_eq!(rows.len(), 2);
        assert!(rows[1].contains("lead"));
        // the kernel list drawn first: the agent list is the column after it
        let frame = format!(
            "top\n╭─╮\n│{:<7}││{:<26}│ right\n│{:<7}││{:<26}│ right\nnot a pane row",
            " ▄▄▄▄▄", " ▾ user", "◆ KS", "   lead  ●"
        );
        let rows = left_rows(&frame);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains("user") && rows[1].contains("lead"), "{rows:?}");
    }

    #[test]
    fn a_project_is_seeded_the_way_the_product_stores_it() {
        let repo = oslayer::mkdtemp("e2e-unit-project-").unwrap();
        let p = Project::new(&repo, "unit").unwrap();
        p.seed_host_agent("agents/user", &json!({"id": "lead", "handler_module": "exec_bridge.tools"})).unwrap();
        let f = p.proj.join(".fantastic/agents/user/agents/lead/agent.yaml");
        assert!(std::fs::read_to_string(f).unwrap().contains("exec_bridge.tools"));
        p.make_home().unwrap();
        assert!(p.home.join("user/setups/ai_agent").is_dir());
        std::fs::remove_dir_all(&repo).unwrap();
    }
}
