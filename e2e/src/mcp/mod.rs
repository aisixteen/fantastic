//! THE MCP FACE of the `fantastic` binary, driven by a SCRIPTED client — no model.
//!
//! The peer of the kernel host driver for the product binary: `fantastic mcp` hosts
//! the rust kernel in-process and speaks MCP over stdio, and every call the client
//! makes is written in the scenario (`scenario.yaml` beside the probe), so what is
//! measured is the binary, not a model's judgement. The binary is a plug:
//! `FANTASTIC_BIN` runs any build; without it `src/tui` is built and
//! `src/target/debug/fantastic` used.
//!
//! * [`client`] — the stdio client (2025-11-25), every read bounded;
//! * [`session`] — a session on a RUNNING kernel's channel ([`session::channel`]);
//! * [`disk`] — the memory store, records and owner-only dirs the scripted runners read.

pub mod client;
pub mod disk;
pub mod session;

use crate::lines::{is_not_allowed, is_unknown_to_agent};
use crate::oslayer;
use crate::probe::Ctx;
use crate::value::cut;
use crate::value::same;
use crate::verdict::Outcome;
use client::Client;
use disk::{dig, holds, row_count, row_has, sorted_names, store_rows, tail, with_vars};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// A fresh run's nonce (12 hex digits), put wherever the scenario says `$NONCE`.
fn nonce() -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{:012x}",
        (n ^ (u128::from(std::process::id()) << 40)) & 0xffff_ffff_ffff
    )
}

/// The binary under test: `FANTASTIC_BIN`, else a fresh build of `src/tui`.
///
/// # Errors
/// A failed build, or a path that is not an executable.
pub async fn resolve_bin(repo: &Path) -> crate::Result<PathBuf> {
    let b = if let Some(p) = std::env::var_os("FANTASTIC_BIN").filter(|p| !p.is_empty()) {
        PathBuf::from(p)
    } else {
        let tui = repo.join("src").join("tui");
        println!("building {} …", tui.display());
        let manifest = tui.join("Cargo.toml");
        let out = tokio::task::spawn_blocking(move || {
            std::process::Command::new("cargo")
                .arg("build")
                .arg("--manifest-path")
                .arg(manifest)
                .output()
        })
        .await??;
        if !out.status.success() {
            let e = String::from_utf8_lossy(&out.stderr);
            println!("{}", tail(&e, 2000));
            return Err("cargo build of src/tui failed".into());
        }
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map_or_else(|| repo.join("src").join("target"), PathBuf::from);
        oslayer::exe(&target.join("debug").join("fantastic"))
    };
    let b = b.canonicalize().unwrap_or(b);
    if !is_executable(&b) {
        return Err(format!("not an executable binary: {}", b.display()).into());
    }
    Ok(b)
}

/// Is `p` a file this user may run?
#[must_use]
pub fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

// ── expectations ─────────────────────────────────────────────────────────────

/// `(raw text, parsed body, isError)` of a `tools/call` reply.
#[must_use]
pub fn tool_body(reply: &Value) -> (String, Option<Value>, bool) {
    let res = &reply["result"];
    let text: String = res["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "text")
        .map(|c| c["text"].as_str().unwrap_or(""))
        .collect();
    let body = serde_json::from_str(&text).ok();
    (text, body, crate::value::truthy(&res["isError"]))
}

/// EVERYTHING ASYNC (#795): a tool call answers its ACK — `{pid, status: accepted}`,
/// `isError` false — and its settle comes as the session's notification. The reply
/// the scenario's expectations read is the settled one, as the tool answered it
/// before: the `send` rows (`data.outcomes`), or a `reflect`'s one result bare;
/// `isError` when no row completed. A tool refused before any call (a shape error) is
/// its reply as it is.
///
/// # Errors
/// No settle in time.
pub async fn settled_reply(
    client: &mut Client,
    tool: &str,
    reply: Value,
) -> crate::Result<(Value, Vec<String>)> {
    let (_, ack, is_err) = tool_body(&reply);
    let pid = match &ack {
        Some(a) if a["status"] == "accepted" => a["pid"].as_i64(),
        _ => None,
    };
    let Some(pid) = pid else {
        return Ok((reply, Vec::new()));
    };
    let mut bad = Vec::new();
    if is_err {
        bad.push(format!("an ack is not an error: {reply}"));
    }
    let p = client.settle(pid).await?;
    let rows = p["data"]["outcomes"].as_array().cloned();
    let Some(rows) = rows.filter(|_| p["type"] == "settle") else {
        bad.push(format!("the settle carries no rows: {p}"));
        return Ok((reply, bad));
    };
    let body = if tool == "reflect" && rows.len() == 1 {
        rows[0]["result"].clone()
    } else {
        Value::Array(rows.clone())
    };
    let all_failed = !rows.is_empty() && rows.iter().all(|r| r["status"] != "completed");
    let text = serde_json::to_string_pretty(&body)?;
    let mut res = json!({"content": [{"type": "text", "text": text}], "isError": all_failed});
    if body.is_object() {
        res["structuredContent"] = body;
    }
    Ok((
        json!({"jsonrpc": "2.0", "id": reply["id"], "result": res}),
        bad,
    ))
}

fn item0(body: &Option<Value>) -> Value {
    match body {
        Some(Value::Array(a)) if !a.is_empty() => a[0].clone(),
        _ => json!({}),
    }
}

fn verbs_of(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Object(m)) => m.get("verbs").cloned().unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

/// One step's expectations against its reply: what is wrong with it.
#[must_use]
pub fn check(step: &Value, reply: &Value) -> Vec<String> {
    let exp = step["expect"].as_object().cloned().unwrap_or_default();
    let mut bad: Vec<String> = Vec::new();
    let (text, body, is_err) = if step.get("tool").is_some() {
        tool_body(reply)
    } else {
        (String::new(), None, false)
    };
    let t160 = cut(&text, 160);
    let body_or_null = body.clone().unwrap_or(Value::Null);
    for (key, want) in &exp {
        match key.as_str() {
            "tool_names" => {
                let got: Vec<Value> = reply["result"]["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| t["name"].clone())
                    .collect();
                if !same(&Value::Array(got.clone()), want) {
                    bad.push(format!("tools {} != {want}", Value::Array(got)));
                }
            }
            "is_error" => {
                if want.as_bool() != Some(is_err) {
                    bad.push(format!("isError {is_err} != {want}: {t160}"));
                }
            }
            "text_contains" => {
                if !text.contains(want.as_str().unwrap_or("\u{0}")) {
                    bad.push(format!("text lacks {want}: {t160}"));
                }
            }
            "body_has_keys" => {
                let missing: Vec<&Value> = want
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|k| {
                        !(body_or_null.is_object()
                            && body_or_null.get(k.as_str().unwrap_or("")).is_some())
                    })
                    .collect();
                if !missing.is_empty() {
                    bad.push(format!("body lacks keys {missing:?}"));
                }
            }
            "item0_verbs_include" => {
                let item = item0(&body);
                let verbs = verbs_of(item.get("result").filter(|r| r.is_object()));
                let missing: Vec<&Value> = want
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| !holds(&verbs, v))
                    .collect();
                if !missing.is_empty() {
                    let res = item
                        .get("result")
                        .map_or_else(String::new, ToString::to_string);
                    bad.push(format!("docs verbs lack {missing:?}: {}", cut(&res, 160)));
                }
            }
            "verbs_include" => {
                let verbs = verbs_of(body.as_ref());
                let missing: Vec<&Value> = want
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| !holds(&verbs, v))
                    .collect();
                if !missing.is_empty() {
                    bad.push(format!("verbs lack {missing:?}"));
                }
            }
            "body_lacks_keys" => {
                // keys a reflect must never show this caller (the root's runtime extras)
                let mut shown: Vec<&str> = want
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|k| body_or_null.get(*k).is_some())
                    .collect();
                shown.sort_unstable();
                if !shown.is_empty() {
                    bad.push(format!("body shows {shown:?}: {t160}"));
                }
            }
            "body_verbs" => {
                // the verbs a reflect lists, exactly (none listed counts as [])
                let verbs = verbs_of(body.as_ref());
                let got = if verbs.is_object() || verbs.is_array() {
                    sorted_names(&verbs)
                } else {
                    vec![verbs.to_string()]
                };
                let want_s = sorted_names(want);
                if got != want_s {
                    bad.push(format!("verbs {got:?} != {want_s:?}: {t160}"));
                }
            }
            "body_unknown" => {
                // a reflect refused: the kernel's unknown answer, no side, no ids
                if !is_unknown_to_agent(&body_or_null, want.as_str().unwrap_or("")) {
                    bad.push(format!(
                        "reflect is not the unknown answer for {want}: {t160}"
                    ));
                }
            }
            "item0_unknown" => {
                let item = item0(&body);
                if !is_unknown_to_agent(&item["result"], want.as_str().unwrap_or("")) {
                    bad.push(format!(
                        "item0 is not the unknown answer for {want}: {t160}"
                    ));
                }
            }
            "item0_not_allowed" => {
                // a call refused on a target the caller sees: `not_allowed` naming the verb
                let item = item0(&body);
                if !is_not_allowed(&item["result"], want.as_str().unwrap_or("")) {
                    bad.push(format!("item0 is not not_allowed naming {want}: {t160}"));
                }
            }
            k if k.starts_with("item0.") => {
                let item = item0(&body);
                let got = dig(&item, &k["item0.".len()..]);
                if !got.is_some_and(|g| same(g, want)) {
                    let g = got.map_or_else(|| "missing".to_string(), ToString::to_string);
                    bad.push(format!("{k} {g} != {want}: {t160}"));
                }
            }
            k => {
                let got = dig(reply, k);
                if want == "present" {
                    if got.is_none() {
                        bad.push(format!("{k} missing"));
                    }
                } else if !got.is_some_and(|g| same(g, want)) {
                    bad.push(format!(
                        "{k} {} != {want}",
                        got.map_or_else(|| "missing".to_string(), ToString::to_string)
                    ));
                }
            }
        }
    }
    bad
}

/// The run's state folder: its `statedir` (relative to the temp dir), else `.fantastic`.
fn state_of(run: &Value, cwd: &Path) -> PathBuf {
    cwd.join(run["statedir"].as_str().unwrap_or(".fantastic"))
}

fn lacking(rel: &str, rec: &Value, fk: &str, fv: &Value) -> Option<String> {
    let as_map = |base: &str| {
        rec.get(base)
            .filter(|v| crate::value::truthy(v))
            .cloned()
            .unwrap_or_else(|| json!({}))
    };
    if let Some(base) = fk.strip_suffix("_has") {
        let m = as_map(base);
        let miss: Vec<&Value> = fv
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| !holds(&m, x))
            .collect();
        return (!miss.is_empty()).then(|| format!("{rel}: {base} lacks {miss:?}"));
    }
    if let Some(base) = fk.strip_suffix("_keys") {
        // exactly these keys (a `can`'s targets)
        let got = sorted_names(&as_map(base));
        let want = sorted_names(fv);
        return (got != want).then(|| format!("{rel}: {base} keys {got:?} != {want:?}"));
    }
    if let Some(base) = fk.strip_suffix("_lacks") {
        // none of these keys (no line naming them)
        let m = as_map(base);
        let held: Vec<&Value> = fv
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| holds(&m, x))
            .collect();
        return (!held.is_empty()).then(|| format!("{rel}: {base} names {held:?}"));
    }
    let got = rec.get(fk).cloned().unwrap_or(Value::Null);
    (!same(&got, fv)).then(|| format!("{rel}: {fk} {got} != {fv}"))
}

fn names_of(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// A run's `after_exit` checks: what is wrong on disk and in the exit.
#[must_use]
pub fn after(
    run: &Value,
    cwd: &Path,
    code: i32,
    stderr: &str,
    state: &mut Map<String, Value>,
) -> Vec<String> {
    let store = state_of(run, cwd);
    let mut bad = Vec::new();
    let exp = run["after_exit"].as_object().cloned().unwrap_or_default();
    for (key, want) in &exp {
        match key.as_str() {
            "exit_code" => {
                if want.as_i64() != Some(i64::from(code)) {
                    bad.push(format!(
                        "exit {code} != {want}; stderr: {}",
                        tail(stderr, 300)
                    ));
                }
            }
            "lock_released" => {
                if store.join("lock.yaml").exists() == want.as_bool().unwrap_or(false) {
                    bad.push(
                        if want.as_bool().unwrap_or(false) {
                            "lock.yaml left behind"
                        } else {
                            "lock.yaml missing"
                        }
                        .to_string(),
                    );
                }
            }
            "files_exist" => bad.extend(
                names_of(want)
                    .into_iter()
                    .filter(|p| !cwd.join(p).exists())
                    .map(|p| format!("missing {p}")),
            ),
            "files_absent" => bad.extend(
                names_of(want)
                    .into_iter()
                    .filter(|p| cwd.join(p).exists())
                    .map(|p| format!("unexpected {p}")),
            ),
            "store_has" => {
                // THE MEMORY STORE: each spec must match at least one row (dotted keys).
                let rows = match store_rows(&store) {
                    Ok(r) => r,
                    Err(e) => {
                        bad.push(format!("memory.db: {e}"));
                        continue;
                    }
                };
                for w in want.as_array().into_iter().flatten() {
                    if !rows.iter().any(|r| row_has(r, w)) {
                        bad.push(format!("memory.db has no row matching {w}"));
                    }
                }
            }
            "record" => {
                for (rel, fields) in want.as_object().into_iter().flatten() {
                    let f = cwd.join(rel);
                    if !f.exists() {
                        bad.push(format!("missing record {rel}"));
                        continue;
                    }
                    let rec = disk::read_yaml(&f).unwrap_or_else(|_| json!({}));
                    for (fk, fv) in fields.as_object().into_iter().flatten() {
                        bad.extend(lacking(rel, &rec, fk, fv));
                    }
                }
            }
            "rows_by" => {
                let n = match row_count(&store, want["agent"].as_str()) {
                    Ok(n) => n,
                    Err(e) => {
                        bad.push(format!("memory.db: {e}"));
                        continue;
                    }
                };
                let at_least = want["at_least"].as_u64().unwrap_or(0) as usize;
                if n < at_least {
                    bad.push(format!(
                        "rows by {}: {n} < {at_least}",
                        want["agent"].as_str().unwrap_or("")
                    ));
                }
            }
            "no_kernel_rows" => match disk::kernel_rows_on_disk(&store) {
                Ok(n) if want.as_bool().unwrap_or(false) && n != 0 => {
                    bad.push(format!(
                        "memory.db holds {n} kernel execution rows (the kernel's store is RAM)"
                    ));
                }
                Ok(_) => {}
                Err(e) => bad.push(format!("memory.db: {e}")),
            },
            "rows_grew" => {
                let before = state.get("rows").and_then(Value::as_u64).unwrap_or(0);
                match row_count(&store, None) {
                    Ok(n) if want.as_bool().unwrap_or(false) && (n as u64) <= before => {
                        bad.push(format!("memory.db did not grow ({before} → {n})"));
                    }
                    Ok(_) => {}
                    Err(e) => bad.push(format!("memory.db: {e}")),
                }
            }
            "mcp_records" => {
                let n = oslayer::walk(&store)
                    .iter()
                    .filter(|p| p.is_file() && p.ends_with(Path::new("agents/mcp/agent.yaml")))
                    .count();
                if want.as_u64() != Some(n as u64) {
                    bad.push(format!("{n} mcp records, want {want}"));
                }
            }
            "stderr_contains" => {
                if !stderr.contains(want.as_str().unwrap_or("\u{0}")) {
                    bad.push(format!("stderr lacks {want}: {}", tail(stderr, 300)));
                }
            }
            // checked while the host still runs
            "lock_held_by_host" => {}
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

/// Wait up to 30 s for `f` to exist, or for `host` to have exited.
pub async fn wait_for(f: impl Fn() -> std::path::PathBuf, host: &mut tokio::process::Child) {
    for _ in 0..300 {
        if f().exists() || host.try_wait().ok().flatten().is_some() {
            return;
        }
        // NO EVENT: the file lands on disk with no notice to the run (the host's exit is read beside it)
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A host kernel's stop: its SIGTERM (CTRL_BREAK), a kill 30 s later. Its exit code.
pub async fn stop_host(host: &mut tokio::process::Child) -> i32 {
    if let Some(pid) = host.id() {
        oslayer::stop_group(pid);
    }
    match tokio::time::timeout(Duration::from_secs(30), host.wait()).await {
        Ok(Ok(st)) => client::exit_code(st),
        _ => {
            if let Some(pid) = host.id() {
                oslayer::kill_group(pid);
            }
            let _ = host.kill().await;
            -9
        }
    }
}

/// Run `scenario.yaml` of the probe's dir against the `fantastic` binary.
///
/// # Errors
/// A scenario that cannot be read, a binary that cannot be had; a step that fails is a
/// failure in the verdict, not an error.
pub async fn run_scenario(ctx: &Ctx) -> crate::Result<Outcome> {
    let binary = resolve_bin(&ctx.repo).await?;
    let nonce = nonce();
    let raw = serde_json::to_string(&disk::load_scenario(&ctx.dir)?)?.replace("$NONCE", &nonce);
    let sc: Value = serde_json::from_str(&raw)?;
    println!(
        "E15 · {}\n  binary: {}",
        sc["title"].as_str().unwrap_or("mcp"),
        binary.display()
    );

    let tmp = oslayer::mkdtemp("e2e-mcp-")?;
    let home = match oslayer::throwaway_home() {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e.into());
        }
    };
    let out = scenario_runs(&sc, &binary, &tmp, &home).await;
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::remove_dir_all(&home);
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

async fn scenario_runs(
    sc: &Value,
    binary: &Path,
    cwd: &Path,
    home: &Path,
) -> crate::Result<Vec<String>> {
    let mut failures: Vec<String> = Vec::new();
    let mut state = Map::new();
    for (name, body) in sc["fixture"].as_object().into_iter().flatten() {
        let p = cwd.join(name);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&p, body.as_str().unwrap_or(""))?;
    }
    for run in sc["runs"].as_array().into_iter().flatten() {
        let name = run["name"].as_str().unwrap_or("").to_string();
        let argv = names_of(&run["argv"]);
        println!("\n── run: {name}  argv={argv:?}");
        // A HOST: a kernel already running in the directory (`fantastic <host_argv>`),
        // which `fantastic mcp` must attach to.
        let mut host = None;
        if run.get("host_argv").is_some() {
            let mut cmd = tokio::process::Command::new(binary);
            cmd.args(names_of(&run["host_argv"]))
                .current_dir(cwd)
                .env("FANTASTIC_HOME", home)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            oslayer::group_tokio(&mut cmd);
            let mut h = cmd.spawn()?;
            let state = state_of(run, cwd);
            let sock = || session::channel(&state, "mcp.sock");
            wait_for(sock, &mut h).await;
            if !sock().exists() {
                failures.push(format!(
                    "{name}/host: no MCP channel {} (host exit {:?})",
                    sock().display(),
                    h.try_wait().ok().flatten().map(client::exit_code)
                ));
            }
            host = Some(h);
        }
        let mut client = Client::spawn(binary, &argv, cwd, home)?;
        let vars = run["vars"].as_object().cloned().unwrap_or_default();
        for (i, step) in run["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| with_vars(s, &vars))
            .enumerate()
        {
            let label = step["call"]
                .as_str()
                .or_else(|| step["notify"].as_str())
                .map_or_else(
                    || format!("tool {}", step["tool"].as_str().unwrap_or("None")),
                    str::to_string,
                );
            let bad = match step_once(&mut client, &step).await {
                Ok(Some(bad)) => bad,
                Ok(None) => {
                    println!("  · {label}");
                    continue;
                }
                // a dead process is a failure, not a crash of the runner
                Err(e) => vec![format!("Error: {e}")],
            };
            let mark = if bad.is_empty() { "✓" } else { "✕" };
            println!(
                "  {mark} {i:02} {label}{}",
                if bad.is_empty() {
                    String::new()
                } else {
                    format!("  — {}", bad.join(" · "))
                }
            );
            failures.extend(
                bad.into_iter()
                    .map(|b| format!("{name}/{i:02} {label}: {b}")),
            );
        }
        let code = client.close(Duration::from_secs(30)).await;
        if let Some(mut h) = host {
            // the lock is still the host's: the client ran no kernel
            let lock = disk::read_yaml(&state_of(run, cwd).join("lock.yaml"))
                .unwrap_or_else(|_| json!({}));
            if run["after_exit"]["lock_held_by_host"]
                .as_bool()
                .unwrap_or(false)
                && lock["pid"].as_u64() != h.id().map(u64::from)
            {
                failures.push(format!(
                    "{name}/after: lock pid {} != host {:?}",
                    lock["pid"],
                    h.id()
                ));
            }
            let hc = stop_host(&mut h).await;
            if hc != 0 {
                failures.push(format!("{name}/host: exit {hc}"));
            }
        }
        let bad = after(run, cwd, code, &client.stderr(), &mut state);
        println!(
            "  {} after exit (code {code}){}",
            if bad.is_empty() { "✓" } else { "✕" },
            if bad.is_empty() {
                String::new()
            } else {
                format!("  — {}", bad.join(" · "))
            }
        );
        failures.extend(bad.into_iter().map(|b| format!("{name}/after: {b}")));
    }
    Ok(failures)
}

/// One step: `None` for a notification (no check), else what is wrong with the reply.
async fn step_once(client: &mut Client, step: &Value) -> crate::Result<Option<Vec<String>>> {
    if let Some(n) = step["notify"].as_str() {
        client.notify(n, step.get("params").cloned()).await?;
        return Ok(None);
    }
    let mut acked: Vec<String> = Vec::new();
    let reply = if let Some(tool) = step["tool"].as_str() {
        let args = step.get("args").cloned().unwrap_or_else(|| json!({}));
        let reply = client
            .call("tools/call", Some(json!({"name": tool, "arguments": args})))
            .await?;
        let (reply, ack) = settled_reply(client, tool, reply).await?;
        acked = ack;
        reply
    } else {
        client
            .call(
                step["call"].as_str().unwrap_or(""),
                step.get("params").cloned(),
            )
            .await?
    };
    acked.extend(check(step, &reply));
    Ok(Some(acked))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_reply(text: &str, err: bool) -> Value {
        json!({"result": {"content": [{"type": "text", "text": text}], "isError": err}})
    }

    #[test]
    fn expectations_read_the_settled_reply() {
        let step = json!({"tool": "send", "expect": {
            "is_error": false, "item0.status": "completed", "text_contains": "hello", "item0_verbs_include": ["list"]}});
        let body =
            json!([{"status": "completed", "result": {"verbs": {"list": 1}, "text": "hello"}}]);
        assert!(check(&step, &tool_reply(&body.to_string(), false)).is_empty());
        let bad = check(&step, &tool_reply("[]", true));
        assert_eq!(bad.len(), 4, "{bad:?}");
    }

    #[test]
    fn the_refusals_and_a_plain_path() {
        let step =
            json!({"tool": "send", "expect": {"item0_not_allowed": "delete", "is_error": true}});
        let body = json!([{"result": {"reason": "not_allowed", "arg": "delete", "hint": "h"}}]);
        assert!(check(&step, &tool_reply(&body.to_string(), true)).is_empty());
        let step = json!({"call": "initialize", "expect": {"result.protocolVersion": "2025-11-25", "result.capabilities.tools": "present", "error.code": -32601}});
        let r = json!({"result": {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}}}});
        assert_eq!(
            check(&step, &r),
            vec!["error.code missing != -32601".to_string()]
        );
    }

    #[test]
    fn record_checks_read_a_line_set() {
        let rec =
            json!({"handler_module": "web_mcp.tools", "can": {"canvas_root": {}, "user": {}}});
        assert_eq!(
            lacking("r", &rec, "can_keys", &json!(["user", "canvas_root"])),
            None
        );
        assert!(lacking("r", &rec, "can_keys", &json!(["user"])).is_some());
        assert_eq!(lacking("r", &rec, "can_lacks", &json!(["mcp"])), None);
        assert!(lacking("r", &rec, "can_has", &json!(["mcp"])).is_some());
        assert_eq!(
            lacking("r", &rec, "handler_module", &json!("web_mcp.tools")),
            None
        );
    }

    #[test]
    fn vars_pick_this_os_and_keep_a_list_whole() {
        let vars =
            json!({"c": {"posix": "pwd", "nt": "cmd"}, "a": {"posix": [], "nt": ["/c", "cd"]}});
        let step = json!({"command": "{c}", "args": "{a}", "t": "run {c}"});
        let out = with_vars(&step, vars.as_object().unwrap());
        assert_eq!(out, json!({"command": "pwd", "args": [], "t": "run pwd"}));
    }

    #[test]
    fn a_nonce_is_twelve_hex() {
        let n = nonce();
        assert_eq!(n.len(), 12);
        assert!(n.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
