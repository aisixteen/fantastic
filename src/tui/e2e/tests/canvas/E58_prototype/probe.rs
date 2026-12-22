//! E58 prototype — from an empty canvas an AI makes a script, the exec agent that
//! runs it and the UI wired both ways; then changes it. Scored by clicking.
//!
//! Why whole product: a real model makes a script, an exec agent and a UI wired both ways, and the score is by clicking in a real browser.

use fantastic_e2e::browser::rig::{ask_seeded, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::SystemTime;

pub const PROBE: Probe = Probe { id: "prototype", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ASK: &str = "Prototype a ticker: a script printing an increasing counter, one line a second; an exec agent that may run exactly that script; one panel with Start and Stop and a live log of the script's lines.";
const CHANGE: &str = "Change it: count by 10 instead, and show the last value big in its own panel.";

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `[int(n) for n in re.findall(r"(?<![\w.])(\d{1,7})(?![\w.])", text)]`: each maximal run of
/// 1-7 digits with no word character or dot on either side. A job's number (`#15`, `job 15`,
/// `job_id: 15`) is no count: the runner's own cell shows one while its job runs.
fn numbers(text: &str) -> Vec<i64> {
    let cs: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        if !cs[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < cs.len() && cs[i].is_ascii_digit() {
            i += 1;
        }
        let before_ok = start == 0 || !(word(cs[start - 1]) || cs[start - 1] == '.');
        let after_ok = i >= cs.len() || !(word(cs[i]) || cs[i] == '.');
        if i - start <= 7 && before_ok && after_ok && !names_a_job(&cs[..start]) {
            out.push(cs[start..i].iter().collect::<String>().parse().unwrap_or(0));
        }
    }
    out
}

/// Does the text before a number say it is a job's?
fn names_a_job(before: &[char]) -> bool {
    if before.last() == Some(&'#') {
        return true;
    }
    let near: String = before[before.len().saturating_sub(16)..].iter().collect::<String>().to_lowercase();
    let near = near.trim_end_matches(|c: char| c.is_whitespace() || ":=`'\"#".contains(c));
    ["job", "job_id", "job id", "pid"].iter().any(|w| near.strip_suffix(w).is_some_and(|r| !r.chars().last().is_some_and(word)))
}

/// What one panel's text says its count is: its largest, its first and its last number (a log
/// kept from an earlier run holds a high one; a log may put its newest line first or last).
type Shown = [Option<i64>; 3];

fn shown(text: &str) -> Shown {
    let ns = numbers(text);
    [ns.iter().max().copied(), ns.first().copied(), ns.last().copied()]
}

/// Every panel's [`Shown`], in page order. The chat is a panel too and its text has numbers of
/// its own, so each panel is followed by itself, never the page as a whole.
async fn panels(pg: &Page) -> Result<Vec<Shown>> {
    Ok(Ui::new(pg).panel_texts().await?.iter().map(|t| shown(t)).collect())
}

/// Over these reads, did one panel's count go up twice in a row by `step` (or a few steps, for
/// a panel that draws less often than the count moves), on multiples of `step`?
fn counted_up(reads: &[Vec<Shown>], step: i64) -> bool {
    let most = reads.iter().map(Vec::len).max().unwrap_or(0);
    (0..most).any(|panel| {
        (0..3).any(|k| {
            let mut seen: Vec<i64> = reads.iter().filter_map(|r| r.get(panel).and_then(|p| p[k])).collect();
            seen.dedup();
            let up = |a: i64, b: i64| b % step == 0 && (step..=5 * step).contains(&(b - a));
            seen.windows(3).any(|w| w[0] % step == 0 && up(w[0], w[1]) && up(w[1], w[2]))
        })
    })
}

/// One panel's count goes up by `step` within `secs`, from now on.
async fn grows(pg: &Page, step: i64, secs: f64) -> Result<bool> {
    let reads = std::sync::Mutex::new(Vec::<Vec<Shown>>::new());
    // the page's own changes (DOM, else its frames) wake each read; `secs` is the guard
    pg.until_fn(secs, || async {
        let now = panels(pg).await?;
        let mut reads = reads.lock().expect("lock");
        if reads.last() != Some(&now) {
            reads.push(now);
        }
        Ok(counted_up(&reads, step))
    })
    .await
}

/// After a 3 s grace, every panel's count holds for 5 s.
async fn still(pg: &Page) -> Result<bool> {
    // an ABSENCE window: the grace before a hold that must NOT change, counted in the page's own frames (about 3 s)
    pg.frames(180).await?;
    let a = panels(pg).await?;
    // an ABSENCE window: the counts must not change; no event says they did not (about 5 s of the page's frames)
    pg.frames(300).await?;
    Ok(panels(pg).await? == a)
}

/// A panel showing ONE number, a multiple of 10 (a label beside it is fine; a log has many).
async fn big(pg: &Page) -> Result<bool> {
    for b in Ui::new(pg).panel_texts().await? {
        let nums: Vec<i64> = b.lines().filter(|l| !l.trim().is_empty() && l.trim().chars().all(|c| c.is_ascii_digit())).filter_map(|l| l.trim().parse().ok()).collect();
        if nums.len() == 1 && nums[0] > 0 && nums[0] % 10 == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn made_script(rig: &Rig, t0: SystemTime) -> Vec<String> {
    fantastic_e2e::oslayer::walk(&rig.proj)
        .into_iter()
        .filter(|p| p.is_file())
        .filter_map(|p| {
            let rel = p.strip_prefix(&rig.proj).ok()?.to_path_buf();
            let fresh = std::fs::metadata(&p).and_then(|m| m.modified()).is_ok_and(|m| m >= t0);
            (fresh && !rel.components().any(|c| c.as_os_str() == ".fantastic")).then(|| rel.to_string_lossy().into_owned())
        })
        .collect()
}

fn exec_agents(rig: &Rig) -> Vec<Value> {
    fantastic_e2e::oslayer::walk(&rig.proj.join(".fantastic").join("agents"))
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n == "agent.yaml"))
        .map(|f| fantastic_e2e::browser::canvas::yaml_or_empty(&f))
        .filter(|r| r["handler_module"] == "exec_bridge.tools")
        .collect()
}

/// The text of an `allowed` list, as far as a name lookup needs it.
fn allowed_text(e: &Value) -> String {
    match &e["allowed"] {
        Value::Array(a) => a.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string)).collect::<Vec<_>>().join(", "),
        Value::Null if e.get("allowed").is_none() => String::new(),
        Value::Null => "None".into(),
        v => v.to_string(),
    }
}

async fn drive(rig: &mut Rig, t0: SystemTime) -> Result<(Map<String, Value>, Value)> {
    let mut r = Map::new();
    let lim = |k: &str| rig.limits[k].as_f64().unwrap_or(0.0);
    let (p1, p2, quiet) = (lim("pass1_seconds"), lim("pass2_seconds"), lim("quiet_seconds"));
    let rp = rig.page(1900, 1100, &[]).await?;
    // pass 1: its limit, less pass 2 and both passes' clicks
    let (done1, said1) = ask_seeded(&rp, ASK, p1, quiet).await?;
    // the made scripts land on disk: the project's file events wake each read (10 s is the guard)
    fantastic_e2e::fswatch::until(&rig.proj, || !made_script(rig, t0).is_empty(), 10.0).await;
    let scripts = made_script(rig, t0);
    let names: Vec<String> = scripts.iter().map(|s| std::path::Path::new(s).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
    let execs = exec_agents(rig);
    r.insert("script_written".into(), json!(!scripts.is_empty()));
    // `allowed` is regexes (`ticker\.py`): unescape before looking for the name
    r.insert("exec_runs_it".into(), json!(execs.iter().any(|e| names.iter().any(|n| allowed_text(e).replace('\\', "").contains(n.as_str())))));
    let ui = Ui::new(&rp);
    let start = ui.press_panel_button("start", 8.0).await?;
    r.insert("start_clicked".into(), json!(start));
    // RAPID: an effect is waited for only when its click landed
    let counts = start && grows(&rp, 1, 20.0).await?;
    r.insert("counts".into(), json!(counts));
    let stop = ui.press_panel_button("stop", 8.0).await?;
    r.insert("stop_clicked".into(), json!(stop));
    // it STOPS only if it counted first — holding still never started is no stop
    r.insert("stops".into(), json!(counts && stop && still(&rp).await?));
    ui.chat(0).say(CHANGE).await?;
    let done2 = ui.chat(0).wait_quiet(p2, quiet).await?;
    rp.settled().await?; // the changed panel's frame has reloaded and drawn
    let start2 = ui.press_panel_button("start", 8.0).await?;
    r.insert("start2_clicked".into(), json!(start2));
    r.insert("counts_by_10".into(), json!(start2 && grows(&rp, 10, 30.0).await?));
    r.insert("big_value".into(), json!(big(&rp).await?));
    ui.press_panel_button("stop", 8.0).await?;
    rig.close_page(rp).await?;
    let info = json!({"pass1_quiet": done1, "pass2_quiet": done2, "scripts": scripts,
        "execs": execs.iter().map(|e| json!({"id": e["id"], "allowed": e["allowed"]})).collect::<Vec<_>>(), "answer1": said1});
    Ok((r, info))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.init_with_chat((250, 300), &json!({}), &[], &[]).await?;
    let t0 = SystemTime::now();
    let res = drive(&mut rig, t0).await;
    rig.stop().await;
    let (checks, info) = res?;
    rig.summary.insert("checks".into(), Value::Object(checks.clone()));
    for (k, v) in info.as_object().into_iter().flatten() {
        rig.summary.insert(k.clone(), v.clone());
    }
    println!("info: {info}");
    let ok = checks.values().all(fantastic_e2e::value::truthy);
    let marks: Vec<String> = checks.iter().map(|(k, v)| format!("{k}={}", if fantastic_e2e::value::truthy(v) { "✓" } else { "✗" })).collect();
    Ok(rig.finish(ok, &marks.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_standalone_runs_of_up_to_seven_digits() {
        assert_eq!(numbers("tick 10, 20.\n30"), vec![10, 30]);
        assert_eq!(numbers("v1.2 x5 a_7 12345678 1234567 (8)"), vec![1_234_567, 8]);
        assert_eq!(numbers("3.5"), Vec::<i64>::new());
        assert_eq!(numbers("7"), vec![7]);
    }

    fn reads(panels: &[&[&str]]) -> Vec<Vec<Shown>> {
        panels.iter().map(|r| r.iter().map(|t| shown(t)).collect()).collect()
    }

    #[test]
    fn a_count_goes_up_in_one_panel_whatever_the_others_show() {
        let chat = "The panel is visible at 640×440; jobs 9636 and 11223 ran 10, 20, 30.";
        assert!(counted_up(&reads(&[&[chat, "tick 1"], &[chat, "tick 1\ntick 2"], &[chat, "tick 1\ntick 2\ntick 3"]]), 1));
        assert!(!counted_up(&reads(&[&[chat, "tick 1"], &[chat, "tick 1"]]), 1), "nothing moves");
        assert!(!counted_up(&reads(&[&[chat, "10\n20\n30"]]), 10), "text already there is no count");
    }

    #[test]
    fn a_count_goes_up_by_its_step() {
        let run = |ns: &[&str]| reads(&ns.iter().map(std::slice::from_ref).collect::<Vec<_>>());
        assert!(counted_up(&run(&["21", "0", "1", "2"]), 1), "a cleared log");
        assert!(counted_up(&run(&["0\n21\n0", "0\n21\n0\n1", "0\n21\n0\n1\n2"]), 1), "a log that goes on");
        assert!(counted_up(&run(&["0", "2", "4"]), 1), "drawn every other count");
        assert!(!counted_up(&run(&["0", "21", "0", "21"]), 1), "cleared and drawn again");
        assert!(counted_up(&run(&["10", "20", "30"]), 10));
        assert!(!counted_up(&run(&["10", "20", "30"]), 1));
        assert!(!counted_up(&run(&["8", "9", "10", "11", "12"]), 10), "still by one");
    }

    #[test]
    fn a_jobs_number_is_no_count() {
        assert_eq!(numbers("#15351 python3 ticker.py 3s running 5"), vec![5]);
        assert_eq!(numbers("Job 7444\n1\n2"), vec![1, 2]);
        assert_eq!(numbers("server job: `12`, job_id=13, pid 14, 15 jobs"), vec![15]);
        assert_eq!(numbers("jobs 3\nsubjob 4"), vec![3, 4]);
    }

    #[test]
    fn allowed_is_searched_unescaped() {
        let e = json!({"allowed": ["^python ticker\\.py$"]});
        assert!(allowed_text(&e).replace('\\', "").contains("ticker.py"));
    }
}
