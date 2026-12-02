//! harness/mute_form — the launcher's MUTE FORM, with no model and no kernel.
//!
//! A scenario or test declares `muted: "#<issue>: <one-line reason>"`. The launcher then
//!   a) does not run it;
//!   b) reports it SKIP with the text `muted #<issue>: <reason>`, counted with the skips;
//!   c) refuses a mute that is not of that form (no issue, no reason);
//!   e) the browser tests (`uses_chrome`) are told apart from the rest (they share the
//!      `E2E_CHROME_LANES` slots);
//!   d) reads the key from every declaration file the suite loads (`test.yaml`,
//!      `scenario.yaml`) — here, the real suite: every `muted:` in the tree is well formed.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::suite::{self, TestCase};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PROBE: Probe = Probe { id: "mute_form", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

fn case(group: &str, id: &str, extra: Value) -> TestCase {
    let mut doc: Map<String, Value> = extra.as_object().cloned().unwrap_or_default();
    doc.insert("id".into(), json!(id));
    doc.insert("group".into(), json!(group));
    TestCase {
        id: id.to_string(),
        group: group.to_string(),
        title: "T".into(),
        dir: PathBuf::new(),
        rel: String::new(),
        costs: "free".into(),
        runtime: id.split_once(':').map(|(_, r)| r.to_string()),
        env: BTreeMap::new(),
        doc,
    }
}

/// Every `test.yaml` / `scenario.yaml` under the suite's roots (any runner), parsed.
fn declarations(repo: &Path) -> Result<Vec<(String, Map<String, Value>)>> {
    let mut out = Vec::new();
    for root in &fantastic_e2e::harness().test_roots {
        for group in sorted(&repo.join(root)) {
            for test in sorted(&group) {
                for name in ["test.yaml", "scenario.yaml"] {
                    let f = test.join(name);
                    if f.is_file() {
                        let doc: Value = serde_yaml::from_str(&std::fs::read_to_string(&f)?)
                            .map_err(|e| format!("{}: {e}", f.display()))?;
                        let rel = f.strip_prefix(repo).unwrap_or(&f).to_string_lossy().replace('\\', "/");
                        out.push((rel, doc.as_object().cloned().unwrap_or_default()));
                    }
                }
            }
        }
    }
    Ok(out)
}

fn sorted(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut c = Checks::new();
    let muted = case("g", "t:rust", json!({"muted": "#616: waits for the redesign"}));
    let live = case("g", "u:rust", json!({}));

    // the note and the form
    let note = muted.mute_note();
    c.need(note.as_deref() == Some("muted #616: waits for the redesign"), format!("the note: {note:?}"));
    c.need(live.mute_note().is_none(), "a test with no `muted:` has no note");
    c.need(suite::check_muted(&[muted.clone(), live.clone()]).is_empty(), "a well-formed mute passes the form check");
    let forms = [json!(""), json!("no issue"), json!("#: no number"), json!("#12"), json!("#12:"), json!("#12:   "),
                 json!(12), json!(["#1: x"])];
    for form in forms {
        let bad = case("g", "t:rust", json!({"muted": form.clone()}));
        c.need(suite::check_muted(&[bad]).len() == 1, format!("refused: muted: {form}"));
    }

    // not run, reported SKIP with the text, counted as a skip. The synthetic case (a
    // muted test whose command would fail loudly if started) is the launcher's own unit
    // test `a_muted_test_is_not_started_and_reports_skip`; here the launcher is run on a
    // muted free test of the real suite, when the suite has one (never a particular one)
    let real: Vec<TestCase> = suite::load(&ctx.repo, &fantastic_e2e::harness().test_roots)?.into_iter().filter(|t| t.muted().is_some() && t.free()).collect();
    match real.first() {
        None => println!("  .. no free muted test in the suite to launch (the launcher's own unit test holds the skip)"),
        Some(t) => {
            let exe = std::env::current_exe()?;
            let mut cmd = tokio::process::Command::new(&exe);
            cmd.args(["--only-free", "--id", &t.id]).env_remove("RUNTIME").kill_on_drop(true);
            let out = tokio::time::timeout(std::time::Duration::from_secs(120), cmd.output())
                .await
                .map_err(|_| "the launcher child did not finish in 120 s")??;
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let want = t.mute_note().unwrap_or_default();
            let skip_line = text.lines().find(|l| l.trim_start().starts_with("SKIP") && l.contains(&t.name()));
            c.need(skip_line.is_some_and(|l| l.contains(&want)), format!("state skip, note {want:?}: {skip_line:?}"));
            c.need(out.status.success(), format!("a skip does not fail the run: {:?}", out.status.code()));
            let logdir = text.lines().find_map(|l| l.strip_prefix("═══ logs: ")).map(str::trim).map(PathBuf::from);
            let log = logdir.map(|d| d.join(suite::log_name(&t.name())));
            let body = log.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            c.need(body.contains(&want), "its log carries the text");
            c.need(!body.contains("E2E-VERDICT"), "its probe was not started (no verdict in its log)");
        }
    }

    // a browser test takes one of the Chrome slots first; a kernel-only one does not
    c.need(suite::uses_chrome("canvas", None) && suite::uses_chrome("home", None), "canvas and home tests are browser tests");
    c.need(suite::uses_chrome("scenario", Some("canvas")), "a scenario on the canvas runner is a browser test");
    c.need(!suite::uses_chrome("kernel", Some("rust")) && !suite::uses_chrome("scenario", Some("tui")), "a kernel or TUI test is not");

    // the real suite: the declaration files are read, every mute is well formed
    let mut bad: Vec<String> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for (rel, doc) in declarations(&ctx.repo)? {
        if let Some(m) = doc.get("muted") {
            names.push(rel.clone());
            if !suite::mute_form_ok(m) {
                bad.push(format!("{rel}: muted: {m}"));
            }
        }
    }
    c.need(bad.is_empty(), format!("every `muted:` in the suite is well formed: {bad:?}"));
    println!("  muted in the suite: {names:?}");
    let f = c.failures();
    Ok(Outcome::of(f.is_empty(), format!("{} failed{}", f.len(), f.first().map(|x| format!(" — first: {x}")).unwrap_or_default())))
}
