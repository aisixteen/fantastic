//! kernel/folder_bundles — a folder under `.fantastic/bundles/` as an agent kind. NO MODEL.
//!
//! Folder bundles (`bundle.yaml`, `base: py_agent`, a stdlib program importing the
//! reference helper `fantastic_agent.py`) on the PACKAGED rust host, every call
//! through `web_rest`:
//!
//!   1. COLD LOAD: folders written BEFORE boot are read by the root loader (rust
//!      through the fs clamp); a seeded instance record resolves and answers;
//!   2. CATALOG + DOCS: `reflect rest bundles=all` (own tree, the whole catalog) lists
//!      the folder (its one row by `bundle_names`); `reflect <instance> part=docs` reads bundle.yaml;
//!      a caller holding only `call` on the root sees no catalog; `of` is refused;
//!   3. CREATE: an instance of the folder answers its verbs; reflect names its base
//!      and a running program; delete kills the program; py_agent itself is a base;
//!   4. HOT LOAD: a folder added after boot loads on `reload_bundle`; an edited
//!      program + reload restarts the live instance; a failed reload keeps the
//!      previous load; reload of no folder is not_found;
//!   5. NOT FATAL: an unparsable bundle.yaml and one without `sentence` are listed
//!      with their error; an instance of a refused folder answers `unhandled`;
//!   6. RESERVED VERBS: a bundle declaring `reflect` is refused; a bundle declaring
//!      the kernel verb `ps` loads but `ps` on its instance is the kernel's answer;
//!   7. every program is gone after the kernel stops.

use fantastic_e2e::host::{ensure_runtime, runtime, Faces, HostKernel};
use fantastic_e2e::lines::{call, ROOT};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "folder_bundles", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ECHO_DOC: &str = "Echo the text back with the program's pid. Returns {echo, pid}.";
const ECHO_LINE: &str = "args: text:string (req) \u{2014} Echo the text back with the program's pid";
const CALL_S: Duration = Duration::from_secs(30);

fn decl(doc: &str, schema: Option<Value>) -> Value {
    json!({"doc": doc, "schema": schema.unwrap_or_else(|| json!({"type": "object", "properties": {}}))})
}

fn echo() -> Value {
    decl(ECHO_DOC, Some(json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]})))
}

fn program(version: &str, extra: &str) -> String {
    format!(
        "import os\nimport fantastic_agent as fa\n\ndef echo(p):\n    return {{'echo': '{version}' + ':' + str(p.get('text')), 'pid': os.getpid()}}\n\ndef ps(p):\n    return {{'from_program': True}}\n\nfa.serve({{'echo': echo{extra}}})\n"
    )
}

struct Bundle<'a> {
    version: &'a str,
    verbs: Option<Value>,
    extra: &'a str,
    raw: Option<String>,
}

impl Default for Bundle<'_> {
    fn default() -> Self {
        Self { version: "v1", verbs: None, extra: "", raw: None }
    }
}

fn bundle(repo: &Path, root: &Path, name: &str, b: Bundle<'_>) -> Result<PathBuf> {
    let helper = repo.join("src/lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py");
    let folder = root.join(".fantastic/bundles").join(name);
    std::fs::create_dir_all(&folder)?;
    std::fs::copy(helper, folder.join("fantastic_agent.py"))?;
    std::fs::write(folder.join("agent.py"), program(b.version, b.extra))?;
    if let Some(raw) = b.raw {
        std::fs::write(folder.join("bundle.yaml"), raw)?;
        return Ok(folder);
    }
    let doc = json!({"base": "py_agent", "sentence": format!("The {name} test agent."),
                     "command": [fantastic_e2e::kernel_fx::pyexec::python()?, "agent.py"], "verbs": b.verbs.unwrap_or_else(|| json!({"echo": echo()}))});
    std::fs::write(folder.join("bundle.yaml"), serde_yaml::to_string(&doc)?)?;
    Ok(folder)
}

fn alive(pid: &Value) -> bool {
    pid.as_u64().is_some_and(|p| oslayer::pid_alive(p as u32))
}

async fn gone(pid: &Value) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < end {
        if !alive(pid) {
            return true;
        }
        // NO EVENT: the pid is the kernel's child, not this probe's (no SIGCHLD here)
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

async fn send(hk: &HostKernel, target: &str, payload: Value) -> Result<Value> {
    Ok(hk.send_timeout(target, payload, CALL_S).await?.data)
}

async fn catalog(hk: &HostKernel) -> Result<Map<String, Value>> {
    let r = send(hk, "rest", json!({"type": "reflect", "tree": "none", "bundles": "all"})).await?;
    let mut out = Map::new();
    for b in r["bundles"].as_array().into_iter().flatten() {
        if b.get("folder").is_some() {
            if let Some(n) = b["name"].as_str() {
                out.insert(n.to_string(), b.clone());
            }
        }
    }
    Ok(out)
}

fn s(v: &Value) -> String {
    match v {
        Value::Null => "None".to_string(),
        Value::String(x) => x.clone(),
        o => o.to_string(),
    }
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-folder-bundles-")?;
    let mut c = Checks::new();
    let mut pids: Vec<(String, Value)> = Vec::new();
    let out = steps(&ctx, &spec, &work, &mut c, &mut pids).await;
    // 7 · the kernel stopped: every program with it
    for (aid, pid) in &pids {
        c.need(gone(pid).await, format!("{aid}'s program is gone after the kernel stops (pid {})", s(pid)));
    }
    for (_, pid) in &pids {
        if alive(pid) {
            oslayer::kill_group(pid.as_u64().unwrap_or(0) as u32);
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(
    ctx: &Ctx,
    spec: &fantastic_e2e::host::KernelSpec,
    work: &Path,
    c: &mut Checks,
    pids: &mut Vec<(String, Value)>,
) -> Result<()> {
    let repo = &ctx.repo;
    let py = fantastic_e2e::kernel_fx::pyexec::python()?;
    // ── before boot: the folders and one seeded instance of `cold` ──
    bundle(repo, work, "cold", Bundle::default())?;
    bundle(repo, work, "broken", Bundle { raw: Some("base: py_agent\nsentence: [unclosed\n  verbs: {\n".into()), ..Bundle::default() })?;
    bundle(repo, work, "nosentence", Bundle {
        raw: Some(format!("base: py_agent\ncommand: [{}, agent.py]\nverbs: {{echo: {{doc: 'Echo.', schema: {{type: object}}}}}}\n", json!(py))),
        ..Bundle::default()
    })?;
    bundle(repo, work, "reserved", Bundle {
        verbs: Some(json!({"echo": echo(), "reflect": decl("Mine.", None)})),
        extra: ", 'reflect': ps",
        ..Bundle::default()
    })?;
    bundle(repo, work, "sysverb", Bundle {
        verbs: Some(json!({"echo": echo(), "ps": decl("The program's ps.", None)})),
        extra: ", 'ps': ps",
        ..Bundle::default()
    })?;
    let seeded = work.join(".fantastic/agents/web/agents/rest/agents/cold1");
    std::fs::create_dir_all(&seeded)?;
    std::fs::write(seeded.join("agent.yaml"),
                   serde_yaml::to_string(&json!({"id": "cold1", "handler_module": "cold", "parent_id": "rest"}))?)?;

    // Every instance lives under `rest` (position). `reload_bundle` is the ROOT
    // loader's verb, so `rest` (and `web`, which caps it) holds it on the root.
    let mut hk = HostKernel::boot_with(spec, work, Faces { root_verbs: vec!["reload_bundle".into()], ..Faces::default() }).await?;
    let root = hk.root_id.clone();
    let r = steps_booted(&hk, repo, work, &root, c, pids).await;
    hk.close().await;
    r
}

#[allow(clippy::too_many_lines)]
async fn steps_booted(
    hk: &HostKernel,
    repo: &Path,
    work: &Path,
    root: &str,
    c: &mut Checks,
    pids: &mut Vec<(String, Value)>,
) -> Result<()> {
    // 1 · cold load: the seeded instance answers right after boot
    let e = send(hk, "cold1", json!({"type": "echo", "text": "a"})).await?;
    c.need(e["echo"] == "v1:a" && e["pid"].is_i64() && e["pid"] != json!(std::process::id()),
           format!("a bundle present at boot cold-loads; its seeded instance answers: {}", short(&e, 300)));
    let cold1_pid = e["pid"].clone();
    pids.push(("cold1".into(), cold1_pid.clone()));

    // 2 · catalog + docs
    let cat = catalog(hk).await?;
    let row = cat.get("cold").cloned().unwrap_or(json!({}));
    c.need(row["base"] == "py_agent" && row["handler_module"] == "cold" && row["sentence"] == "The cold test agent."
           && row.get("error").is_none() && row["folder"].as_str().unwrap_or("").ends_with("bundles/cold"),
           format!("reflect rest bundles=all lists the folder: {}", short(&row, 300)));
    let ids = send(hk, "rest", json!({"type": "reflect", "tree": "none", "bundles": "ids"})).await?;
    c.need(ids["bundles"].as_array().is_some_and(|a| a.iter().any(|x| x == "cold")),
           format!("reflect rest bundles=ids names it: {}", short(&ids["bundles"], 300)));
    let one = send(hk, "rest", json!({"type": "reflect", "tree": "none", "bundles": "all", "bundle_names": ["cold"]})).await?;
    let all = one["bundles"].as_array().cloned().unwrap_or_default();
    let rows: Vec<&Value> = all.iter().filter(|b| b["name"] == "cold").collect();
    // a folder bundle declares no record schema (bundle.yaml has none), so its
    // row carries none; `bundle_names` narrows the catalog to that one row
    c.need(rows.len() == 1 && all.len() == 1 && rows[0]["handler_module"] == "cold",
           format!("bundle_names=[cold] gives the bundle's one catalog row: {}", short(&one["bundles"], 300)));
    let di = send(hk, "cold1", json!({"type": "reflect", "part": "docs"})).await?;
    c.need(di["verbs"]["echo"] == ECHO_LINE, format!("reflect <instance> part=docs: bundle.yaml's signature: {}", short(&di, 300)));
    let dd = send(hk, "cold1", json!({"type": "reflect", "part": "docs", "tier": "detailed"})).await?;
    let dde = s(&dd["verbs"]["echo"]);
    let dde = if dd["verbs"]["echo"].is_null() { String::new() } else { dde };
    c.need(dde.starts_with(ECHO_DOC) && dde.contains("text:string (req)"),
           format!("part=docs tier=detailed: the full doc + the declared arguments: {}", short(&dd, 300)));
    let of = send(hk, "kernel", json!({"type": "reflect", "of": "cold"})).await?;
    c.need(of["reason"] == "bad_arg" && of["arg"] == "of", format!("reflect of=<bundle> is refused bad_arg of: {}", short(&of, 300)));
    // a caller holding only `call` on the root sees no catalog there
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": "nob",
                               "can": {ROOT: call(&["reflect"])}})).await?;
    c.need(rec["id"] == "nob", format!("create nob (reflect on the root only): {}", short(&rec, 300)));
    let nb = send(hk, "nob", json!({"type": "send", "target": "kernel",
                                    "payload": {"type": "reflect", "tree": "none", "bundles": "all"}})).await?;
    let nbr = if fantastic_e2e::value::truthy(&nb["result"]) { nb["result"].clone() } else { json!({}) };
    c.need(nbr["id"] == root && nbr.get("bundles").is_none(),
           format!("nob's reflect of the root at call level carries no bundles key: {}", short(&nbr, 300)));

    // 3 · create an instance; reflect it; delete kills its program
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "cold", "id": "c2"})).await?;
    c.need(rec["id"] == "c2", format!("create_agent handler_module=cold: {}", short(&rec, 300)));
    let e2 = send(hk, "c2", json!({"type": "echo", "text": "b"})).await?;
    c.need(e2["echo"] == "v1:b" && !e2["pid"].is_null() && e2["pid"] != cold1_pid,
           format!("its verb answers from its own program: {}", short(&e2, 300)));
    let rf = send(hk, "c2", json!({"type": "reflect"})).await?;
    c.need(rf["base"] == "py_agent" && rf["bundle"] == "cold" && rf["program"] == "running" && rf["sentence"] == "The cold test agent.",
           format!("instance reflect: base, bundle, running program: {}", short(&rf, 300)));
    let un = send(hk, "c2", json!({"type": "nope"})).await?;
    c.need(un["reason"] == "unhandled", format!("an undeclared verb is unhandled: {}", short(&un, 300)));
    let dl = send(hk, root, json!({"type": "delete_agent", "id": "c2"})).await?;
    c.need(!fantastic_e2e::value::truthy(&dl["error"]), format!("delete_agent c2: {}", short(&dl, 300)));
    c.need(gone(&e2["pid"]).await, format!("delete kills the program (pid {})", s(&e2["pid"])));
    let base = send(hk, root, json!({"type": "create_agent", "parent_id": "rest", "handler_module": "py_agent.tools", "id": "p0"})).await?;
    c.need(base["reason"] == "invalid_meta" && s(&base["error"]).contains("base"),
           format!("py_agent itself is a base, not an agent: {}", short(&base, 300)));

    // 4 · hot load: a new folder, an edited program, a failed reload
    let folder = bundle(repo, work, "hot", Bundle::default())?;
    let hr = send(hk, "kernel", json!({"type": "reload_bundle", "name": "hot"})).await?;
    c.need(hr == json!({"reloaded": "hot", "instances": []}), format!("reload_bundle loads a folder added after boot: {}", short(&hr, 300)));
    c.need(catalog(hk).await?.get("hot").is_some_and(|b| b["base"] == "py_agent"), "the hot folder is listed");
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "hot", "id": "h1"})).await?;
    let h = send(hk, "h1", json!({"type": "echo", "text": "c"})).await?;
    c.need(rec["id"] == "h1" && h["echo"] == "v1:c", format!("an instance of the hot folder answers: {}", short(&h, 300)));
    std::fs::write(folder.join("agent.py"), program("v2", ""))?;
    let hr2 = send(hk, "kernel", json!({"type": "reload_bundle", "name": "hot"})).await?;
    c.need(hr2 == json!({"reloaded": "hot", "instances": ["h1"]}), format!("reload names the live instance it restarts: {}", short(&hr2, 300)));
    let h2 = send(hk, "h1", json!({"type": "echo", "text": "c"})).await?;
    c.need(h2["echo"] == "v2:c" && !h2["pid"].is_null() && h2["pid"] != h["pid"],
           format!("the edited program answers the EXISTING instance (new pid): {}", short(&h2, 300)));
    c.need(gone(&h["pid"]).await, format!("the replaced program is gone (pid {})", s(&h["pid"])));
    std::fs::write(folder.join("bundle.yaml"), "base: py_agent\n")?;
    let hr3 = send(hk, "kernel", json!({"type": "reload_bundle", "name": "hot"})).await?;
    c.need(hr3["reason"] == "invalid_meta" && s(&hr3["error"]).contains("sentence"),
           format!("a reload of a malformed bundle.yaml is refused naming the field: {}", short(&hr3, 300)));
    let h3 = send(hk, "h1", json!({"type": "echo", "text": "d"})).await?;
    c.need(h3 == json!({"echo": "v2:d", "pid": h2["pid"]}), format!("the live instance keeps the previous load: {}", short(&h3, 300)));
    c.need(catalog(hk).await?.get("hot").is_some_and(|b| b.get("error").is_none()), "the catalog keeps the previous load too");
    pids.push(("h1".into(), h2["pid"].clone()));
    let nf = send(hk, "kernel", json!({"type": "reload_bundle", "name": "no_such_folder"})).await?;
    c.need(nf["reason"] == "not_found", format!("reload of no folder: {}", short(&nf, 300)));

    // 5 · not fatal: malformed folders are listed with their error
    let cat = catalog(hk).await?;
    let br = cat.get("broken").cloned().unwrap_or(json!({}));
    c.need(s(&br["error"]).contains("does not parse") && br.get("base").is_none(),
           format!("an unparsable bundle.yaml is listed with its error: {}", short(&br, 300)));
    let ns = cat.get("nosentence").cloned().unwrap_or(json!({}));
    c.need(s(&ns["error"]).contains("sentence: required"), format!("a bundle.yaml without sentence is listed with its error: {}", short(&ns, 300)));
    let xb = send(hk, root, json!({"type": "create_agent", "parent_id": "rest", "handler_module": "broken", "id": "x_broken"})).await?;
    let xr = send(hk, "x_broken", json!({"type": "echo", "text": "x"})).await?;
    c.need(xb["reason"] == "bad_arg" && xr["reason"] == "unknown_agent",
           format!("an instance of a refused folder is not created: create={} call={}", short(&xb, 300), short(&xr, 300)));

    // 6 · reserved verbs cannot be shadowed
    let rs = cat.get("reserved").cloned().unwrap_or(json!({}));
    c.need(s(&rs["error"]).contains("reflect") && s(&rs["error"]).contains("answered by the kernel"),
           format!("a bundle declaring `reflect` is refused: {}", short(&rs, 300)));
    let sv = cat.get("sysverb").cloned().unwrap_or(json!({}));
    c.need(sv["base"] == "py_agent" && sv.get("error").is_none(), format!("a bundle declaring the kernel verb `ps` loads: {}", short(&sv, 300)));
    hk.create(json!({"parent_id": "rest", "handler_module": "sysverb", "id": "s1"})).await?;
    let sx = send(hk, "s1", json!({"type": "echo", "text": "s"})).await?;
    c.need(sx["echo"] == "v1:s", format!("its declared verb answers: {}", short(&sx, 300)));
    let p = send(hk, "s1", json!({"type": "ps"})).await?;
    c.need(p["reason"] == "not_here" && !fantastic_e2e::value::truthy(&p["from_program"]),
           format!("`ps` on the instance is the kernel's answer, never the program's: {}", short(&p, 300)));
    let sr = send(hk, "s1", json!({"type": "reflect"})).await?;
    c.need(sr["base"] == "py_agent" && sr["bundle"] == "sysverb", format!("`reflect` on the instance is the kernel's: {}", short(&sr, 300)));
    pids.push(("s1".into(), sx["pid"].clone()));
    Ok(())
}
