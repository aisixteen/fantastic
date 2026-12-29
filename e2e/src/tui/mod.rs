//! THE SHELL ITSELF: `fantastic` in a pseudo-terminal, driven by a SCRIPTED KEYBOARD.
//!
//! The PTY DRIVER is the shell's own rig (`src/tui/e2e/screenshot.rs`, a cargo example
//! of `fantastic-tui`, never shipped): keys in, vt100 frames out as text files. This
//! module runs it — builds or takes the binary and the rig, spawns the rig on a
//! script, reads the frames it wrote — and holds the scenario interpreter that
//! `scenario.yaml` (every key, every expected frame) is data for. No model.
//!
//! THE BINARY IS A PLUG: a prebuilt run (`E2E_ARTIFACTS`) takes the variant built with
//! exactly the scenario's cargo `features`; else `FANTASTIC_BIN`; else the variant the
//! launcher built once before any test ([`prebuild`], into `src/target/e2e/variants`,
//! never the dev binary's target). The binary is COPIED into the run's temp dir.
//!
//! A LIVE scenario declares `live: vllm` (and `costs: live`): the shell talks to the
//! operator's vLLM — `VLLM_ENDPOINT` and `FANTASTIC_AI_MODEL` from the environment
//! (`{vllm_endpoint}` / `{vllm_model}` in the scenario), the key from `VLLM_API_KEY` or
//! the file `VLLM_API_KEY_FILE` names, handed to the shell's environment only — never
//! printed.
//!
//! A scenario with a chat and no model declares `mock: <model>`: a scripted vLLM server
//! ([`crate::mocks`]) runs beside it (`{mock_endpoint}` / `{mock_model}` in the scenario),
//! and a run's `replies:` are its answers, one per pass, in order. A reply is a text, or
//! `{text, rest_after: <frame label>}`: its first line is sent, and the rest only once the
//! script has shot that frame, so the frame shows an answer that is still being written.
//! `model_read:` is what that server must have been asked: a list of texts each, all in the
//! newest message of one of the run's passes.
//! When a frame's check fails, the failure tells when the frame was shot and when each such
//! rest was let go (#1424).
//!
//! A run may `seed:` host records before it starts (`[{path, record}]`, paths
//! under the work dir), `remove:` paths under the work dir before it starts (a record's
//! folder: the agent and its subtree are gone from the next launch), and set its own
//! `timeout` (seconds; default 180).

use crate::mcp::disk::{self, row_count, rows_text, tail};
use crate::mcp::{client, is_executable, wait_for};
use crate::mocks::{Mock, Opts, Provider};
use crate::oslayer;
use crate::probe::Ctx;
use crate::verdict::Outcome;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

/// The e2e builds' OWN target dir, repo-relative: the dev binary
/// (`src/target/debug/fantastic`, often linked as `~/.local/bin/fantastic`) keeps the
/// features its owner built it with.
pub const E2E_TARGET: &str = "src/target/e2e";

/// The prebuilt shell a scenario with these cargo `features` runs
/// (`fantastic-e2e build` writes one per feature set): `fantastic-tui-<f1+f2|none>`.
#[must_use]
pub fn variant_name(features: &[String]) -> String {
    let mut f: Vec<&str> = features.iter().map(String::as_str).collect();
    f.sort_unstable();
    format!(
        "fantastic-tui-{}",
        if f.is_empty() {
            "none".to_string()
        } else {
            f.join("+")
        }
    )
}

/// The e2e target's build lock (`src/target/e2e/.e2e-build.lock`, the file the other
/// runners lock too), held while the returned file lives.
///
/// # Errors
/// An unwritable target dir.
pub fn cargo_lock_dir(repo: &Path) -> crate::Result<std::fs::File> {
    let target = repo.join(E2E_TARGET);
    std::fs::create_dir_all(&target)?;
    Ok(oslayer::exclusive_lock(&target.join(".e2e-build.lock"))?)
}

/// `cargo build` in the CLI crate with `what`, into the e2e target dir.
fn cargo_build(repo: &Path, what: &[String]) -> crate::Result<()> {
    let out = std::process::Command::new("cargo")
        .arg("build")
        .arg("--manifest-path")
        .arg(repo.join("src").join("tui").join("Cargo.toml"))
        .args(what)
        .env("CARGO_TARGET_DIR", repo.join(E2E_TARGET))
        .output()?;
    if out.status.success() {
        return Ok(());
    }
    println!("{}", tail(&String::from_utf8_lossy(&out.stderr), 2000));
    Err(format!("cargo build {} failed", what.join(" ")).into())
}

/// Where a local run's launcher leaves each shell variant and the PTY rig ([`prebuild`]).
pub const VARIANTS: &str = "src/target/e2e/variants";

/// The cargo args of the shell built with EXACTLY `features` (the default build links
/// all four backends, #278).
fn variant_args(features: &[String]) -> Vec<String> {
    let mut what = vec!["--no-default-features".to_string()];
    if !features.is_empty() {
        what.extend(["--features".to_string(), features.join(",")]);
    }
    what
}

/// BUILD ONCE, BEFORE ANY TEST: each shell variant in `sets` and the PTY rig, copied into
/// [`VARIANTS`] (the old ones removed first). A test that built its own under the shared
/// lock was charged the build, and a loaded run killed it for no progress.
///
/// # Errors
/// A failed build or copy.
pub fn prebuild(repo: &Path, sets: &std::collections::BTreeSet<Vec<String>>) -> crate::Result<()> {
    let _lock = cargo_lock_dir(repo)?;
    let (target, dir) = (repo.join(E2E_TARGET).join("debug"), repo.join(VARIANTS));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    for features in sets {
        println!("building the shell {}…", variant_name(features));
        cargo_build(repo, &variant_args(features))?;
        std::fs::copy(
            oslayer::exe(&target.join("fantastic")),
            oslayer::exe(&dir.join(variant_name(features))),
        )?;
    }
    println!("building the PTY rig…");
    cargo_build(repo, &["--example".to_string(), "screenshot".to_string()])?;
    std::fs::copy(
        oslayer::exe(&target.join("examples").join("screenshot")),
        oslayer::exe(&dir.join("screenshot")),
    )?;
    Ok(())
}

/// `(the shell binary, the PTY rig)`, both copied into `into`.
///
/// The shell is built WITH EXACTLY the scenario's `features` (a scenario that checks
/// "not in this build" needs a build without that backend): a prebuilt run takes that
/// feature set's variant; else `FANTASTIC_BIN`; else it is built here. The rig is
/// `FANTASTIC_TUI_RIG` (prebuilt), else built here.
///
/// # Errors
/// A failed build or a path that is not an executable.
pub async fn resolve(
    repo: &Path,
    features: &[String],
    into: &Path,
) -> crate::Result<(PathBuf, PathBuf)> {
    let (repo, features, into) = (repo.to_path_buf(), features.to_vec(), into.to_path_buf());
    // the build AND the copy under one lock: another test's build (other features) cannot
    // land in between; a wait behind another test's build says so on its beat (a silent
    // queue is stopped for no progress)
    let lock = crate::browser::builds::build_lock(&repo.join(E2E_TARGET)).await?;
    tokio::task::spawn_blocking(move || -> crate::Result<(PathBuf, PathBuf)> {
        let _lock = lock;
        let mut b: Option<PathBuf> =
            if let Some(a) = std::env::var_os("E2E_ARTIFACTS").filter(|a| !a.is_empty()) {
                let a = PathBuf::from(a);
                Some(oslayer::exe(
                    &a.canonicalize().unwrap_or(a).join(variant_name(&features)),
                ))
            } else {
                std::env::var_os("FANTASTIC_BIN")
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from)
            };
        let (target, built) = (repo.join(E2E_TARGET), repo.join(VARIANTS));
        let prebuilt = oslayer::exe(&built.join(variant_name(&features)));
        if b.is_none() && prebuilt.is_file() {
            b = Some(prebuilt);
        }
        if b.is_none() {
            let what = variant_args(&features);
            println!(
                "building {} {}…",
                repo.join("src/tui").display(),
                what.join(" ")
            );
            cargo_build(&repo, &what)?;
            b = Some(oslayer::exe(&target.join("debug").join("fantastic")));
        }
        let rig = if let Some(r) = std::env::var_os("FANTASTIC_TUI_RIG").filter(|p| !p.is_empty()) {
            let r = PathBuf::from(r);
            r.canonicalize().unwrap_or(r)
        } else if oslayer::exe(&built.join("screenshot")).is_file() {
            oslayer::exe(&built.join("screenshot"))
        } else {
            cargo_build(&repo, &["--example".to_string(), "screenshot".to_string()])?;
            oslayer::exe(&target.join("debug").join("examples").join("screenshot"))
        };
        let mut out = Vec::new();
        for p in [b.expect("a binary was named or built"), rig] {
            let p = p.canonicalize().unwrap_or(p);
            if !is_executable(&p) {
                return Err(format!("not an executable: {}", p.display()).into());
            }
            let dst = into.join(p.file_name().ok_or("a binary has a name")?);
            crate::browser::builds::private_copy(&p, &dst)?;
            out.push(dst);
        }
        let rig = out.pop().expect("two paths");
        Ok((out.pop().expect("two paths"), rig))
    })
    .await?
}

/// What one run of the rig left: its `exit: <code>` line and the frames it shot.
pub struct RigRun {
    /// The rig's stdout and stderr.
    pub out: String,
    /// The frames dir.
    pub frames: PathBuf,
}

/// Run the rig over a script: `rig <binary> <script> <frames_dir>` with `env`. The
/// rig is bounded: past `timeout` its group is killed and the run is an error.
///
/// # Errors
/// A rig that cannot be spawned, or one that outlasts `timeout`.
pub async fn run_rig(
    rig: &Path,
    binary: &Path,
    script: &Path,
    frames: &Path,
    env: &[(String, String)],
    timeout: Duration,
) -> crate::Result<RigRun> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let mut cmd = tokio::process::Command::new(rig);
    cmd.arg(binary)
        .arg(script)
        .arg(frames)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    oslayer::group_tokio(&mut cmd);
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let so = child.stdout.take().ok_or("no rig stdout")?;
    let mut se = child.stderr.take().ok_or("no rig stderr")?;
    // a wait the screen did not meet is told at once: a run stopped before its frames are
    // read has no other word on where it stood (#1424)
    let began = std::time::Instant::now();
    let a = tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(so).split(b'\n');
        let mut v = Vec::new();
        while let Ok(Some(line)) = lines.next_segment().await {
            let said = String::from_utf8_lossy(&line);
            if missed_wait(&said) {
                let at = began.elapsed().as_secs_f64();
                println!(
                    "  · not on the screen in time, at {at:.1} s: {}",
                    said.trim()
                );
            }
            v.extend_from_slice(&line);
            v.push(b'\n');
        }
        v
    });
    let b = tokio::spawn(async move {
        let mut v = Vec::new();
        let _ = se.read_to_end(&mut v).await;
        v
    });
    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return Err(e.into()),
        Err(_) => {
            // The rig leads its own group, but the shell it runs sits in a PTY of its own
            // (a new session, `setsid`), outside that group: this reaches the rig, not
            // the shell. The shell exits on its own when the PTY closes with the rig.
            if let Some(p) = pid {
                oslayer::kill_group(p);
            }
            let _ = child.kill().await;
            return Err(format!("the PTY rig outlasted {}s", timeout.as_secs()).into());
        }
    }
    let mut out = String::from_utf8_lossy(&a.await?).to_string();
    out.push_str(&String::from_utf8_lossy(&b.await?));
    Ok(RigRun {
        out,
        frames: frames.to_path_buf(),
    })
}

/// Whether the rig's line says that an `until` or a `gone` of the script ran out of time.
fn missed_wait(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("until: timeout ") || line.starts_with("gone: timeout ")
}

/// The frames a run shot, label to text (a label shot twice keeps the last).
#[must_use]
pub fn frames_by_label(dir: &Path) -> BTreeMap<String, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "txt"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut out = BTreeMap::new();
    for p in files {
        let stem = p
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let label = stem
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start_matches('_')
            .to_string();
        out.insert(label, std::fs::read_to_string(&p).unwrap_or_default());
    }
    out
}

// ── frames ───────────────────────────────────────────────────────────────────

fn subst_text(word: &str, subst: &[(String, String)]) -> String {
    let mut w = word.to_string();
    for (k, v) in subst {
        w = w.replace(k, v);
    }
    w
}

/// What is wrong with one frame's text against its expectations.
#[must_use]
pub fn check_frame(label: &str, text: &str, want: &Value) -> Vec<String> {
    let mut bad = Vec::new();
    let words = |k: &str| -> Vec<String> {
        want[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    for w in words("contains") {
        if !text.contains(&w) {
            bad.push(format!("frame {label}: lacks {w:?}"));
        }
    }
    for w in words("lacks") {
        if text.contains(&w) {
            bad.push(format!("frame {label}: shows {w:?}"));
        }
    }
    if let Some(want_block) = want.get("contains_block_title").and_then(Value::as_bool) {
        // the FANTASTIC block title is hundreds of cells
        let has = text.matches('█').count() >= 40;
        if has != want_block {
            bad.push(format!(
                "frame {label}: block title {}",
                if want_block { "missing" } else { "present" }
            ));
        }
    }
    bad
}

// ── a live scenario ──────────────────────────────────────────────────────────

/// Name/value pairs: a substitution table, an environment.
pub type Pairs = Vec<(String, String)>;

/// What a live scenario takes from the environment: its substitutions and the shell's
/// extra env. Nothing is guessed: what is missing is named.
///
/// # Errors
/// A missing variable.
pub fn live_env(kind: &str, endpoint: &str) -> crate::Result<(Pairs, Pairs)> {
    if kind != "vllm" {
        return Err(format!("live: only `vllm` is wired, got {kind:?}").into());
    }
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut miss: Vec<&str> = Vec::new();
    let model = var("FANTASTIC_AI_MODEL");
    if model.is_none() {
        miss.push("FANTASTIC_AI_MODEL");
    }
    let mut key = var("VLLM_API_KEY");
    if key.is_none() {
        if let Some(f) = var("VLLM_API_KEY_FILE") {
            let f = match f.strip_prefix("~/") {
                Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
                None => PathBuf::from(f),
            };
            key = Some(std::fs::read_to_string(f)?.trim().to_string()).filter(|k| !k.is_empty());
        }
    }
    if key.is_none() {
        miss.push("VLLM_API_KEY (or VLLM_API_KEY_FILE)");
    }
    if !miss.is_empty() {
        return Err(format!("live vllm scenario: set {}", miss.join(", ")).into());
    }
    // what the KV table does when it is full is the operator's, from the environment —
    // nothing is guessed (the counts are read from the server)
    let sizing = [("{vllm_kv_overflow}", "VLLM_KV_OVERFLOW")];
    let miss: Vec<&str> = sizing
        .iter()
        .map(|(_, v)| *v)
        .filter(|v| var(v).is_none())
        .collect();
    if !miss.is_empty() {
        return Err(format!("live vllm scenario: set {}", miss.join(", ")).into());
    }
    let key = key.unwrap_or_default();
    let mut subst = vec![
        ("{vllm_endpoint}".to_string(), endpoint.to_string()),
        ("{vllm_model}".to_string(), model.unwrap_or_default()),
    ];
    subst.extend(
        sizing
            .iter()
            .map(|(k, v)| ((*k).to_string(), var(v).unwrap_or_default())),
    );
    Ok((subst, vec![("VLLM_API_KEY".to_string(), key)]))
}

// ── seeding and after-exit checks ────────────────────────────────────────────

/// Write host records (YAML) under the work dir, substitutions applied.
///
/// # Errors
/// An unwritable path or a record that stops being JSON after substitution.
pub fn seed(cwd: &Path, items: &Value, subst: &[(String, String)]) -> crate::Result<()> {
    for it in items.as_array().into_iter().flatten() {
        let text = subst_text(&it["record"].to_string(), subst);
        let rec: Value = serde_json::from_str(&text)?;
        let p = cwd.join(it["path"].as_str().ok_or("a seed has no path")?);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, serde_yaml::to_string(&rec)?)?;
    }
    Ok(())
}

/// Delete paths under the work dir before a run (`remove:`), a folder with all it holds.
/// A path that is not there fails, so a moved record is named rather than silently kept.
///
/// # Errors
/// A path that is empty, absolute, climbs out of the work dir, or is not there.
pub fn remove(cwd: &Path, items: &Value) -> crate::Result<()> {
    for rel in list(items) {
        let p = Path::new(&rel);
        if p.as_os_str().is_empty()
            || !p
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(format!("remove: {rel:?} is not a path under the work dir").into());
        }
        let at = cwd.join(p);
        if at.is_dir() {
            std::fs::remove_dir_all(&at)?;
        } else if at.exists() {
            std::fs::remove_file(&at)?;
        } else {
            return Err(format!("remove: {rel} is not there").into());
        }
    }
    Ok(())
}

// ── a scripted model server ──────────────────────────────────────────────────

/// The scenario's scripted vLLM server (`mock: <model>`). It streams as a model does, a
/// few characters at a time: an answer comes in pieces, and the scenes shoot the screen
/// while it does.
async fn mock_server(model: &str) -> crate::Result<Mock> {
    let opts = Opts {
        frame_chars: 12,
        gap: Duration::from_millis(60),
        ..Opts::default()
    };
    Mock::start_with(Provider::Vllm, model, opts).await
}

/// A rest let go: the label of the frame it waited for, and when.
type LetGo = (String, SystemTime);

/// Queue a run's `replies` on `mock`. For each reply with a `rest_after`, a task opens its
/// gate once the frame of that label is in `frames` and ends with when it did (`None`: the
/// frame never came); dropping the set ends them.
fn queue_replies(
    mock: &Mock,
    replies: &Value,
    frames: &Path,
    timeout: Duration,
) -> crate::Result<tokio::task::JoinSet<Option<LetGo>>> {
    let mut gates = tokio::task::JoinSet::new();
    for r in replies.as_array().into_iter().flatten() {
        let text = r
            .as_str()
            .or_else(|| r["text"].as_str())
            .ok_or("a reply has no text")?;
        mock.reply(&[text]);
        if let Some(label) = r["rest_after"].as_str() {
            let gate = mock.hold_rest(text);
            let (dir, label) = (frames.to_path_buf(), label.to_string());
            gates.spawn(async move {
                let shot = || frames_by_label(&dir).contains_key(&label);
                if !crate::fswatch::until(&dir, shot, timeout.as_secs_f64()).await {
                    return None;
                }
                let at = SystemTime::now();
                gate.notify_one();
                Some((label, at))
            });
        }
    }
    Ok(gates)
}

/// The rests let go so far, once the run is over: the tasks still waiting have none.
fn let_go(mut gates: tokio::task::JoinSet<Option<LetGo>>) -> Vec<LetGo> {
    let mut all = Vec::new();
    while let Some(ended) = gates.try_join_next() {
        all.extend(ended.ok().flatten());
    }
    all
}

/// The entries of `want` (a run's `model_read`: each a list of texts) that no request of
/// `asked` holds whole in its newest message.
fn unread(asked: &[Value], want: &Value) -> Vec<String> {
    let newest: Vec<String> = asked.iter().map(crate::mocks::newest_message).collect();
    let held = |texts: &[String]| newest.iter().any(|m| texts.iter().all(|t| m.contains(t)));
    want.as_array()
        .into_iter()
        .flatten()
        .map(list)
        .filter(|texts| !held(texts))
        .map(|texts| format!("the model was sent no message with {texts:?}: {newest:?}"))
        .collect()
}

/// When frame `label` was shot and when each held rest of the run's `replies` was let go, in
/// seconds from the run's start: an answer that lacks a line on its frame had ended by then,
/// or had not (#1424).
fn timing(
    label: &str,
    shot: Option<SystemTime>,
    began: SystemTime,
    replies: &Value,
    gone: &[LetGo],
) -> String {
    let at = |t: SystemTime| match t.duration_since(began) {
        Ok(d) => format!("at {:.3} s", d.as_secs_f64()),
        Err(e) => format!("{:.3} s before the start", e.duration().as_secs_f64()),
    };
    let mut said = format!(
        "frame {label}: shot {}",
        shot.map_or_else(|| "at a time the file does not tell".into(), at)
    );
    for held in replies.as_array().into_iter().flatten() {
        let Some(after) = held["rest_after"].as_str() else {
            continue;
        };
        let when = gone.iter().find(|(l, _)| l == after).map_or_else(
            || "never let go".into(),
            |(_, t)| format!("let go {}", at(*t)),
        );
        said.push_str(&format!("; the rest held for frame {after} was {when}"));
    }
    said
}

fn list(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// A run's `after_exit` checks: what is wrong on disk and in the exit.
#[must_use]
pub fn after(run: &Value, cwd: &Path, out: &str, state: &mut Map<String, Value>) -> Vec<String> {
    let store = cwd.join(".fantastic");
    let code = out
        .lines()
        .find_map(|l| l.strip_prefix("exit:").map(|r| r.trim().to_string()))
        .unwrap_or_else(|| "none".to_string());
    let mut bad = Vec::new();
    for (key, want) in run["after_exit"].as_object().into_iter().flatten() {
        let on = want.as_bool().unwrap_or(false);
        match key.as_str() {
            "exit_code" => {
                if code != crate::mcp::disk::text_of(want) {
                    bad.push(format!(
                        "exit {code} != {}",
                        crate::mcp::disk::text_of(want)
                    ));
                }
            }
            "dir_untouched" => {
                let mut left: Vec<String> = std::fs::read_dir(cwd)
                    .map(|rd| {
                        rd.flatten()
                            .map(|e| e.file_name().to_string_lossy().to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                left.sort();
                if on && !left.is_empty() {
                    bad.push(format!(
                        "the directory was written before any key: {left:?}"
                    ));
                }
            }
            "lock_released" => {
                if store.join("lock.yaml").exists() == on {
                    bad.push("lock.yaml left behind".to_string());
                }
            }
            "files_exist" => bad.extend(
                list(want)
                    .into_iter()
                    .filter(|p| !cwd.join(p).exists())
                    .map(|p| format!("missing {p}")),
            ),
            "files_absent" => bad.extend(
                list(want)
                    .into_iter()
                    .filter(|p| cwd.join(p).exists())
                    .map(|p| format!("unexpected {p}")),
            ),
            "file_contains" => {
                // {path: [text, …]} — each file holds each text
                for (p, words) in want.as_object().into_iter().flatten() {
                    let f = cwd.join(p);
                    let body = if f.is_file() {
                        std::fs::read_to_string(&f).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    if body.is_empty() {
                        bad.push(format!("missing {p}"));
                    } else {
                        bad.extend(
                            list(words)
                                .into_iter()
                                .filter(|w| !body.contains(w.as_str()))
                                .map(|w| format!("{p} lacks {w:?}")),
                        );
                    }
                }
            }
            "rows_contain" => {
                let text = match rows_text(&store) {
                    Ok(t) => t,
                    Err(e) => {
                        bad.push(format!("memory.db: {e}"));
                        continue;
                    }
                };
                bad.extend(
                    list(want)
                        .into_iter()
                        .filter(|w| !text.contains(w.as_str()))
                        .map(|w| format!("no memory row holds {w:?}")),
                );
            }
            "no_kernel_rows" => match disk::kernel_rows_on_disk(&store) {
                Ok(n) if on && n != 0 => bad.push(format!(
                    "memory.db holds {n} kernel execution rows (the kernel's store is RAM)"
                )),
                Ok(_) => {}
                Err(e) => bad.push(format!("memory.db: {e}")),
            },
            "rows_grew" => {
                let before = state.get("rows").and_then(Value::as_u64).unwrap_or(0);
                match row_count(&store, None) {
                    Ok(n) if on && (n as u64) <= before => {
                        bad.push(format!("memory.db did not grow ({before} → {n})"))
                    }
                    Ok(_) => {}
                    Err(e) => bad.push(format!("memory.db: {e}")),
                }
            }
            other => bad.push(format!("unknown after_exit check {other:?}")),
        }
    }
    match row_count(&store, None) {
        Ok(n) => {
            state.insert("rows".into(), json!(n));
        }
        Err(e) => bad.push(format!("memory.db: {e}")),
    }
    bad
}

// ── the scenario ─────────────────────────────────────────────────────────────

/// Run `scenario.yaml` of the probe's dir against the `fantastic` shell in a PTY.
///
/// # Errors
/// A scenario that cannot be read, a binary or a live environment that cannot be had;
/// a run that fails is a failure in the verdict, not an error.
pub async fn run_scenario(ctx: &Ctx) -> crate::Result<Outcome> {
    let sc = disk::load_scenario(&ctx.dir)?;
    let name = ctx
        .dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let tmp = oslayer::mkdtemp("e2e-tui-")?;
    let home = match oslayer::throwaway_home() {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e.into());
        }
    };
    let out = scenario_in(ctx, &sc, &name, &tmp, &home).await;
    let _ = std::fs::remove_dir_all(&home);
    // a binary still running (a shell the script could not stop) must not fail the
    // run's verdict by its cleanup
    let _ = std::fs::remove_dir_all(&tmp);
    let failures = out?;
    if !failures.is_empty() {
        println!("\nFAILURES:");
        for f in &failures {
            println!("  · {f}");
        }
    }
    Ok(Outcome::of(
        failures.is_empty(),
        if failures.is_empty() {
            "all runs green".to_string()
        } else {
            format!("{} failure(s)", failures.len())
        },
    ))
}

async fn scenario_in(
    ctx: &Ctx,
    sc: &Value,
    name: &str,
    tmp: &Path,
    home: &Path,
) -> crate::Result<Vec<String>> {
    let features = list(&sc["features"]);
    let (binary, rig) = resolve(&ctx.repo, &features, tmp).await?;
    println!(
        "{name} · {}\n  binary: {}",
        sc["title"].as_str().unwrap_or(""),
        binary.display()
    );
    let mut subst: Vec<(String, String)> = Vec::new();
    let mut extra_env: Vec<(String, String)> = sc["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), disk::text_of(v)))
        .collect();
    if let Some(kind) = sc["live"].as_str() {
        let (more, env_add) = live_env(kind, ctx.endpoint("VLLM_ENDPOINT")?)?;
        subst.extend(more);
        extra_env.extend(env_add);
        println!(
            "  live: {kind} · {}",
            std::env::var("FANTASTIC_AI_MODEL").unwrap_or_default()
        );
    }
    let mock = match sc["mock"].as_str() {
        Some(model) => {
            let m = mock_server(model).await?;
            subst.push(("{mock_endpoint}".to_string(), m.url()));
            subst.push(("{mock_model}".to_string(), model.to_string()));
            Some(m)
        }
        None => None,
    };
    let cwd = tmp.join("work");
    std::fs::create_dir(&cwd)?;
    let (rows, cols) = (
        sc["screen"]["rows"].as_u64().unwrap_or(30),
        sc["screen"]["cols"].as_u64().unwrap_or(110),
    );
    let mut failures: Vec<String> = Vec::new();
    let mut state = Map::new();
    for run in sc["runs"].as_array().into_iter().flatten() {
        let rname = run["name"].as_str().unwrap_or("").to_string();
        if let Some(items) = run.get("seed").filter(|s| !s.is_null()) {
            seed(&cwd, items, &subst)?;
        }
        if let Some(items) = run.get("remove").filter(|s| !s.is_null()) {
            remove(&cwd, items)?;
        }
        let frames_dir = tmp.join(format!("frames-{rname}"));
        let script = tmp.join(format!("{rname}.script"));
        let mut text = subst_text(run["script"].as_str().unwrap_or(""), &subst);
        // `{name}` in the script: the run's `vars`, each this OS's
        for (k, v) in run["vars"].as_object().into_iter().flatten() {
            text = text.replace(&format!("{{{k}}}"), &disk::text_of(&disk::for_os(v)));
        }
        std::fs::write(&script, text)?;
        let mut env: Vec<(String, String)> =
            vec![("FANTASTIC_HOME".into(), home.display().to_string())];
        env.extend(extra_env.iter().cloned());
        env.push(("FT_CWD".into(), cwd.display().to_string()));
        env.push(("FT_ROWS".into(), rows.to_string()));
        env.push(("FT_COLS".into(), cols.to_string()));
        // `args`: the shell's own arguments (the rig's `FT_ARGS`)
        if let Some(a) = run["args"].as_str().filter(|a| !a.is_empty()) {
            env.push(("FT_ARGS".into(), a.to_string()));
        }
        // `host_argv`: a kernel already running over this work dir (`fantastic <host_argv>`,
        // cwd = the work dir, the rig's home), which the shell run must attach to as a
        // thin client; stopped after the run
        let mut host = None;
        if run.get("host_argv").is_some() {
            let hh = cwd.join("home");
            std::fs::create_dir_all(&hh)?;
            oslayer::make_private(&hh)?;
            let mut cmd = tokio::process::Command::new(&binary);
            cmd.args(list(&run["host_argv"]))
                .current_dir(&cwd)
                .envs(extra_env.iter().map(|(k, v)| (k, v)))
                .env("FANTASTIC_HOME", &hh)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            oslayer::group_tokio(&mut cmd);
            let mut h = cmd.spawn()?;
            let state = cwd.join(run["statedir"].as_str().unwrap_or(".fantastic"));
            let endpoint = || crate::mcp::session::channel(&state, "tui.sock");
            wait_for(endpoint, &mut h).await;
            if !endpoint().exists() {
                let rel = endpoint().display().to_string();
                failures.push(format!(
                    "{rname}/host: no {rel} (host exit {:?})",
                    h.try_wait().ok().flatten().map(client::exit_code)
                ));
            }
            host = Some(h);
        }
        let timeout = Duration::from_secs(run["timeout"].as_u64().unwrap_or(180));
        // `replies`: what the scripted server answers in this run (none left from the last)
        let gates = match &mock {
            Some(m) => {
                std::fs::create_dir_all(&frames_dir)?;
                m.clear();
                Some(queue_replies(m, &run["replies"], &frames_dir, timeout)?)
            }
            None => None,
        };
        let began = SystemTime::now();
        let ran = run_rig(&rig, &binary, &script, &frames_dir, &env, timeout).await;
        let gone = gates.map(let_go).unwrap_or_default();
        if let Some(mut h) = host {
            let _ = crate::mcp::stop_host(&mut h).await;
        }
        let rr = match ran {
            Ok(r) => r,
            Err(e) => {
                println!("  ✕ {rname}  — {e}");
                failures.push(format!("{rname}: {e}"));
                // the later runs would run over a shell this one may have left up, and
                // on into the no-progress stop: the scenario ends here
                break;
            }
        };
        // E2E_TUI_FRAMES=<dir>: keep each run's frames there (debugging a script)
        if let Some(keep) = std::env::var_os("E2E_TUI_FRAMES").filter(|k| !k.is_empty()) {
            let _ = crate::oslayer::copy_tree_skipping(
                &frames_dir,
                &PathBuf::from(keep).join(name).join(&rname),
                &[],
            );
        }
        let mut bad: Vec<String> = Vec::new();
        for (label, want) in run["frames"].as_object().into_iter().flatten() {
            // an expected word may name a run value (`{ctx}`): the one the script typed
            let want: Value = Value::Object(
                want.as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| {
                        let v = match v {
                            Value::Array(a) => Value::Array(
                                a.iter()
                                    .map(|w| {
                                        w.as_str().map_or_else(
                                            || w.clone(),
                                            |s| json!(subst_text(s, &subst)),
                                        )
                                    })
                                    .collect(),
                            ),
                            other => other.clone(),
                        };
                        (k.clone(), v)
                    })
                    .collect(),
            );
            let suffix = format!("_{label}.txt");
            let mut hits: Vec<PathBuf> = std::fs::read_dir(&frames_dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| {
                            p.file_name()
                                .is_some_and(|n| n.to_string_lossy().ends_with(&suffix))
                        })
                        .collect()
                })
                .unwrap_or_default();
            hits.sort();
            let Some(last) = hits.last() else {
                bad.push(format!("no frame {label:?}"));
                continue;
            };
            let frame = std::fs::read_to_string(last).unwrap_or_default();
            let mut got = check_frame(label, &frame, &want);
            if !got.is_empty() {
                // the file is written as the frame is shot: its time is the frame's
                let shot = std::fs::metadata(last).and_then(|m| m.modified()).ok();
                got.push(timing(label, shot, began, &run["replies"], &gone));
                // a failed frame is shown whole: the frames are not kept, and a wrong
                // expectation cannot be told from a wrong screen without it
                println!("  frame {label:?}:");
                for ln in frame.lines() {
                    println!("    | {ln}");
                }
            }
            bad.extend(got);
        }
        if let Some(m) = &mock {
            let asked: Vec<Value> = m.passes().iter().map(|r| r.body_or_empty()).collect();
            bad.extend(unread(&asked, &run["model_read"]));
        }
        bad.extend(after(run, &cwd, &rr.out, &mut state));
        println!(
            "  {} {rname}{}",
            if bad.is_empty() { "✓" } else { "✕" },
            if bad.is_empty() {
                String::new()
            } else {
                format!("  — {}", bad.join(" · "))
            }
        );
        failures.extend(bad.into_iter().map(|b| format!("{rname}: {b}")));
    }
    // E2E_TUI_KEEP=<dir>: keep the run's work dir there (debugging a run)
    if let Some(keep) = std::env::var_os("E2E_TUI_KEEP").filter(|k| !k.is_empty()) {
        let dst = PathBuf::from(keep).join(name);
        for sub in ["home", ".fantastic/agents", ".fantastic/cli"] {
            if cwd.join(sub).is_dir() {
                let _ = crate::oslayer::copy_tree_skipping(&cwd.join(sub), &dst.join(sub), &[]);
            }
        }
    }
    Ok(failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_model_must_have_read_is_looked_for_in_one_newest_message() {
        let pass = |t: &str| json!({"messages": [{"content": "old blue"}, {"content": t}]});
        let asked = [pass("[from tui · re 7]\nred"), pass("hello")];
        assert!(unread(&asked, &json!([["· re ", "red"], ["hello"]])).is_empty());
        assert!(unread(&asked, &Value::Null).is_empty());
        for missing in [json!([["blue"]]), json!([["red", "hello"]])] {
            assert_eq!(unread(&asked, &missing).len(), 1, "{missing}");
        }
    }

    #[test]
    fn remove_deletes_a_record_folder_under_the_work_dir_and_refuses_anything_else() {
        let cwd = std::env::temp_dir().join(format!("e2e-tui-remove-{}", std::process::id()));
        let rec = cwd.join(".fantastic/agents/sidebar/agents/kernels");
        std::fs::create_dir_all(rec.join("agents/x")).unwrap();
        std::fs::write(rec.join("agent.yaml"), "id: kernels\n").unwrap();
        std::fs::write(cwd.join("note.txt"), "n").unwrap();
        remove(
            &cwd,
            &json!([".fantastic/agents/sidebar/agents/kernels", "note.txt"]),
        )
        .unwrap();
        assert!(
            !rec.exists() && !cwd.join("note.txt").exists(),
            "the folder with all it held, and a file"
        );
        assert!(
            cwd.join(".fantastic/agents/sidebar").is_dir(),
            "its parent stays"
        );
        let err = remove(&cwd, &json!([".fantastic/agents/sidebar/agents/kernels"]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("is not there"), "{err}");
        for bad in ["", ".", "../outside", "/etc", ".fantastic/../../x"] {
            let err = remove(&cwd, &json!([bad])).unwrap_err().to_string();
            assert!(
                err.contains("not a path under the work dir"),
                "{bad}: {err}"
            );
        }
        assert!(
            cwd.join(".fantastic").is_dir(),
            "a refused path deletes nothing"
        );
        std::fs::remove_dir_all(&cwd).unwrap();
    }

    #[tokio::test]
    async fn a_reply_with_a_rest_goes_on_once_its_frame_is_shot() {
        let d = oslayer::mkdtemp("e2e-unit-replies-").unwrap();
        let (m, limit) = (mock_server("m").await.unwrap(), Duration::from_secs(60));
        let replies = json!(["whole", {"text": "first\nrest", "rest_after": "seen"}]);
        let mut gates = queue_replies(&m, &replies, &d, limit).unwrap();
        assert_eq!(gates.len(), 1, "only the second reply waits for a frame");
        std::fs::write(d.join("00_other.txt"), "x").unwrap();
        let early = tokio::time::timeout(Duration::from_millis(200), gates.join_next()).await;
        assert!(early.is_err(), "another frame opened the gate");
        let before = SystemTime::now();
        std::fs::write(d.join("01_seen.txt"), "x").unwrap();
        let open = tokio::time::timeout(Duration::from_secs(5), gates.join_next()).await;
        let (label, at) = match open {
            Ok(Some(Ok(Some(gone)))) => gone,
            other => panic!("the gate did not open on its frame: {other:?}"),
        };
        assert_eq!(label, "seen");
        assert!(at >= before, "let go before its frame was there");
        let err = queue_replies(&m, &json!([{"rest_after": "seen"}]), &d, limit)
            .unwrap_err()
            .to_string();
        assert!(err.contains("a reply has no text"), "{err}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[tokio::test]
    async fn only_the_rests_let_go_are_told_once_the_run_is_over() {
        let at = SystemTime::now();
        let mut gates = tokio::task::JoinSet::new();
        gates.spawn(async move { Some(("seen".to_string(), at)) });
        gates.spawn(async { None });
        gates.spawn(std::future::pending());
        // the first two end as they are first run; the third waits for a frame that never comes
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert_eq!(let_go(gates), vec![("seen".to_string(), at)]);
    }

    #[test]
    fn a_failed_frame_tells_when_it_was_shot_and_when_each_rest_was_let_go() {
        let began = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let ms = |n| began + Duration::from_millis(n);
        let replies = json!(["whole", {"text": "a\nb", "rest_after": "first"}, {"text": "c\nd", "rest_after": "second"}]);
        let gone = [("first".to_string(), ms(2_250))];
        assert_eq!(
            timing("first", Some(ms(2_000)), began, &replies, &gone),
            "frame first: shot at 2.000 s; the rest held for frame first was let go at 2.250 s; \
             the rest held for frame second was never let go"
        );
        // a run with no held answer tells the frame's time alone
        assert_eq!(
            timing("end", Some(ms(500)), began, &Value::Null, &[]),
            "frame end: shot at 0.500 s"
        );
        let unknown = timing("end", None, began, &Value::Null, &[]);
        assert!(unknown.contains("does not tell"), "{unknown}");
    }

    #[test]
    fn a_variant_is_its_sorted_features() {
        assert_eq!(variant_name(&[]), "fantastic-tui-none");
        assert_eq!(
            variant_name(&["vllm".into(), "anthropic".into()]),
            "fantastic-tui-anthropic+vllm"
        );
    }

    #[test]
    fn frames_are_checked_by_word_and_by_the_block_title() {
        let want =
            json!({"contains": ["exec", "files"], "lacks": ["✕"], "contains_block_title": false});
        assert!(check_frame("live", "exec files", &want).is_empty());
        let bad = check_frame("live", "exec ✕", &want);
        assert_eq!(
            bad,
            vec![
                "frame live: lacks \"files\"".to_string(),
                "frame live: shows \"✕\"".to_string()
            ]
        );
        let title = "█".repeat(50);
        assert_eq!(
            check_frame("t", &title, &json!({"contains_block_title": false})),
            vec!["frame t: block title present".to_string()]
        );
        assert_eq!(
            check_frame("t", "x", &json!({"contains_block_title": true})),
            vec!["frame t: block title missing".to_string()]
        );
    }

    #[test]
    fn frames_are_labelled_without_their_number() {
        let d = oslayer::mkdtemp("e2e-unit-frames-").unwrap();
        std::fs::write(d.join("00_boot.txt"), "a").unwrap();
        std::fs::write(d.join("01_tree.txt"), "b").unwrap();
        std::fs::write(d.join("02_tree.txt"), "c").unwrap();
        let f = frames_by_label(&d);
        assert_eq!((f["boot"].as_str(), f["tree"].as_str()), ("a", "c"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn after_exit_reads_the_rig_and_the_disk() {
        let cwd = oslayer::mkdtemp("e2e-unit-after-").unwrap();
        std::fs::create_dir_all(cwd.join(".fantastic")).unwrap();
        std::fs::write(cwd.join("a.txt"), "hello world").unwrap();
        let run = json!({"after_exit": {"exit_code": 0, "lock_released": true, "files_exist": ["a.txt", "b.txt"],
                                         "files_absent": ["a.txt"], "file_contains": {"a.txt": ["hello", "nope"]}}});
        let mut st = Map::new();
        let bad = after(&run, &cwd, "noise\nexit: 0\n", &mut st);
        assert_eq!(
            bad,
            vec!["missing b.txt", "unexpected a.txt", "a.txt lacks \"nope\""]
        );
        let bad = after(
            &json!({"after_exit": {"exit_code": 0}}),
            &cwd,
            "exit: timeout\n",
            &mut st,
        );
        assert_eq!(bad, vec!["exit timeout != 0"]);
        std::fs::remove_dir_all(&cwd).unwrap();
    }

    #[test]
    fn a_live_scenario_names_what_is_missing() {
        // (this process has none of the live variables)
        if std::env::var("FANTASTIC_AI_MODEL").is_err() {
            let e = live_env("vllm", "http://x/v1").unwrap_err().to_string();
            assert!(e.contains("FANTASTIC_AI_MODEL"), "{e}");
        }
        assert!(live_env("ollama", "x").is_err());
    }
}
