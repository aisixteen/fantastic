//! kernel/reboot_continuity — the tree a kernel built comes back whole on the
//! next boot of the same directory. NO MODEL.
//!
//! Why whole product: the tree is built through REST, the process is stopped and a new kernel boots the same directory; the state folder and the raw bytes over the octet leg are read back across the restart.
//!
//! The PACKAGED rust host, every call over `web_rest`:
//!
//!   1. BUILD: a three-level chain of agents under the leg (`top` → `mid` → `leaf`),
//!      records carrying extra fields (str, int, float, bool, list, nested map,
//!      unicode), a `can` line on the caller (`top` → `ghost`, written after
//!      `ghost` exists; the target keeps no list); a
//!      `files` file_bridge with sixteen text files, a nested one and a binary one
//!      (raw bytes over the octet leg); an `update_agent` of a field; an agent and
//!      a file DELETED before the stop;
//!   2. AGENT REBOOT in one process (what coding/E75 does to its AI agent):
//!      rows planted in the memory store under `ghost`, `ghost` deleted and
//!      re-created on the same id — its rows are still in the store, the line on it
//!      went with it and is written again; `files`
//!      deleted and re-created on the same root — every file still lists;
//!   3. STOP (SIGTERM) and BOOT the same directory: every id with its parent,
//!      every field, the `can` line, the update, both deletes, the guid (read
//!      from the state folder: root fields are operator only); every file
//!      lists and reads back byte for byte; the agents answer; the id counter
//!      never repeats an id;
//!   4. A SECOND stop + boot with nothing changed in between: the same tree again.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::lines::{call, is_unknown};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{same, short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "reboot_continuity", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const N: usize = 16;
/// Every id the probe creates.
const IDS: [&str; 6] = ["top", "mid", "leaf", "files", "ghost", "gone"];

fn bin() -> Vec<u8> {
    let mut b: Vec<u8> = (0..3).flat_map(|_| 0u8..=255).collect();
    b.extend_from_slice(b"\x00tail\xff");
    b
}

/// The fields `top` carries, every JSON type the record format has to round-trip.
fn extra() -> Value {
    json!({"note": "first", "count": 42, "ratio": 0.25, "flag": true, "tags": ["a", "b", "c"],
           "nested": {"k": [1, {"deep": "yes"}], "empty": {}}, "label": "Київ — ✓"})
}

fn top_can() -> Value {
    json!({"ghost": call(&["work", "started"])})
}

fn file_body(i: usize) -> String {
    format!("file {i}\n{}", "line\n".repeat(i))
}

fn want_files() -> BTreeSet<String> {
    let mut s: BTreeSet<String> = (0..N).filter(|i| *i != 3).map(|i| format!("data/f_{i:02}.txt")).collect();
    s.insert("data/sub/deep.txt".into());
    s.insert("data/blob.bin".into());
    s
}

fn disk_guid(work: &Path) -> Option<String> {
    let t = std::fs::read_to_string(work.join(".fantastic/agent.yaml")).ok()?;
    let v: Value = serde_yaml::from_str(&t).ok()?;
    v["guid"].as_str().filter(|g| !g.is_empty()).map(str::to_string)
}

async fn create(hk: &HostKernel, c: &mut Checks, meta: Value) -> Result<Value> {
    let id = meta["id"].clone();
    let rec = hk.create(meta).await?;
    c.need(rec["id"] == id, format!("create {id}: {}", short(&rec, 200)));
    Ok(rec.data)
}

async fn create_files(hk: &HostKernel, c: &mut Checks) -> Result<()> {
    create(hk, c, json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "files",
                         "root": ".", "allow": ["data"]})).await?;
    Ok(())
}

async fn records(hk: &HostKernel, c: &mut Checks) -> Result<Map<String, Value>> {
    // The LIVE records: the root's `reflect tree=all detail=full`, whose nodes carry
    // each record whole inside `rest`'s tree. A missing id is in no node, and its own
    // reflect gives the unknown answer.
    let mut out = Map::new();
    let rf = hk.send("kernel", json!({"type": "reflect", "tree": "all", "detail": "full"})).await?;
    let mut todo: Vec<Value> = if rf.is_object() { vec![rf["tree"].clone()] } else { vec![] };
    while let Some(n) = todo.pop() {
        if !n.is_object() {
            continue;
        }
        if let Some(id) = n["id"].as_str().filter(|i| IDS.contains(i)) {
            let rec: Map<String, Value> =
                n.as_object().expect("a map").iter().filter(|(k, _)| *k != "children").map(|(k, v)| (k.clone(), v.clone())).collect();
            out.insert(id.to_string(), Value::Object(rec));
        }
        if let Some(ch) = n["children"].as_array() {
            todo.extend(ch.iter().cloned());
        }
    }
    for aid in IDS {
        if !out.contains_key(aid) {
            let r = hk.send(aid, json!({"type": "reflect"})).await?;
            c.need(is_unknown(&r, aid), format!("{aid}: in no tree node, and its reflect is the unknown answer: {}", short(&r, 160)));
        }
    }
    Ok(out)
}

async fn listed(hk: &HostKernel) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for path in ["data", "data/sub"] {
        let r = hk.send("files", json!({"type": "list", "path": path})).await?;
        for f in r["files"].as_array().into_iter().flatten() {
            if f["type"] != "dir" {
                out.insert(f["path"].as_str().unwrap_or("").to_string());
            }
        }
    }
    Ok(out)
}

async fn read_text(hk: &HostKernel, path: &str) -> Result<Option<String>> {
    let r = hk.send("files", json!({"type": "read", "path": path, "limit": 1000})).await?;
    Ok(r["lines"].as_array().map(|ls| ls.iter().map(|l| format!("{}\n", l["text"].as_str().unwrap_or(""))).collect()))
}

async fn read_bin(hk: &HostKernel) -> Result<Option<Vec<u8>>> {
    let r = hk.send("files", json!({"type": "read_stream", "path": "data/blob.bin", "length": 65536})).await?;
    Ok(r.bytes.clone())
}

fn owned_by(owner: &Value, aid: &str) -> bool {
    owner.as_str().is_some_and(|o| o.rsplit('|').next() == Some(aid))
}

/// The conversation rows of `ghost`, from the store's `dump`, oldest first.
async fn ghost_rows(hk: &HostKernel) -> Result<Vec<Value>> {
    let r = hk.send("memory", json!({"type": "dump"})).await?;
    let t = &r["tables"];
    if !truthy(t) {
        return Err(format!("memory dump refused: {}", r.data).into());
    }
    let refs: Map<String, Value> = t["fold_refs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|fr| owned_by(&fr["owner"], "ghost"))
        .map(|fr| (fr["fold"].to_string(), fr["members"].clone()))
        .collect();
    let mut rows: Vec<Value> = t["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| owned_by(&x["owner"], "ghost"))
        .map(|x| {
            let mut row = x["row"].clone();
            if let Some(m) = refs.get(&row["id"].to_string()) {
                row["refs"] = m.clone();
            }
            row
        })
        .collect();
    rows.sort_by_key(|r| r["id"].as_i64().unwrap_or(0));
    Ok(rows)
}

/// Append rows to `ghost`'s conversation; returns the ids. Ids are minted by the
/// kernel under the leg's own key, then the tables are rewritten from above.
async fn plant(hk: &HostKernel, work: &Path, rows: &[Value]) -> Result<Vec<i64>> {
    let r = hk.send("memory", json!({"type": "append", "rows": vec![json!({"kind": "_mint"}); rows.len()]})).await?;
    let minted: Vec<i64> = r["ids"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
    if minted.len() != rows.len() {
        return Err(format!("memory plant(ghost): minting {} ids refused: {}", rows.len(), r.data).into());
    }
    let guid = poll(Duration::from_secs(5), Duration::from_millis(100), || async { Ok(disk_guid(work)) })
        .await?
        .ok_or("memory plant(ghost): the root record carries no guid")?;
    let d = hk.send("memory", json!({"type": "dump"})).await?;
    let mut tables = d["tables"].clone();
    if !truthy(&tables) {
        return Err(format!("memory dump refused: {}", d.data).into());
    }
    let leg_key = format!("{guid}|rest");
    let owner = format!("{guid}|ghost");
    let mut all: Vec<Value> = tables["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| !(x["owner"] == leg_key.as_str() && x["row"]["id"].as_i64().is_some_and(|i| minted.contains(&i))))
        .cloned()
        .collect();
    for (x, id) in rows.iter().zip(&minted) {
        let mut row = x.clone();
        row["id"] = json!(id);
        all.push(json!({"owner": owner, "row": row}));
    }
    tables["rows"] = Value::Array(all);
    let r = hk.send("memory", json!({"type": "inject", "tables": tables})).await?;
    if r["error"].as_str().is_some() {
        return Err(format!("memory inject refused: {}", r.data).into());
    }
    Ok(minted)
}

async fn exec_ids(hk: &HostKernel) -> Result<Vec<i64>> {
    let led = hk.send("kernel", json!({"type": "ledger"})).await?;
    Ok(led["executions"].as_array().into_iter().flatten().filter_map(|e| e["id"].as_i64()).collect())
}

async fn max_exec_id(hk: &HostKernel) -> Result<i64> {
    Ok(exec_ids(hk).await?.into_iter().max().unwrap_or(0))
}

async fn check_tree(hk: &HostKernel, c: &mut Checks, tag: &str, ids_before: i64) -> Result<()> {
    let recs = records(hk, c).await?;
    for (aid, parent) in [("top", "rest"), ("mid", "top"), ("leaf", "mid"), ("files", "rest"), ("ghost", "rest")] {
        let got = recs.get(aid).map_or(Value::Null, |r| r["parent_id"].clone());
        c.need(got == parent, format!("{tag}: {aid} is back under {parent} (got {got})"));
    }
    c.need(!recs.contains_key("gone"), format!("{tag}: the agent deleted before the stop stays deleted"));
    let top = recs.get("top").cloned().unwrap_or(json!({}));
    // THE LIVE FIELDS: one new field written now, and the kernel persists the WHOLE
    // record it holds in memory. The stored record then carries every field only if
    // the reboot hydrated it.
    let touch = format!("{tag}-{}", fantastic_e2e::ws::token("t").replace('-', ""));
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": "top", "touch": touch})).await?;
    c.need(r["updated"] == true, format!("{tag}: update top's touch: {}", short(&r, 160)));
    let touch_s = touch.as_str();
    let stored = poll(Duration::from_secs(10), Duration::from_millis(100), || async move {
        let s = hk.stored("top")?;
        Ok((s["touch"] == touch_s).then_some(s))
    })
    .await?;
    let stored = match stored {
        Some(s) => s,
        None => hk.stored("top")?,
    };
    let mut want = extra();
    want["note"] = json!("second");
    want["touch"] = json!(touch);
    let diff: Vec<String> = want
        .as_object()
        .expect("a map")
        .iter()
        .filter(|(k, v)| !same(&stored[k.as_str()], v))
        .map(|(k, v)| format!("{k}: ({}, {v})", stored[k.as_str()]))
        .collect();
    c.need(
        diff.is_empty(),
        format!("{tag}: every field of top round-trips, the update kept: {}", if diff.is_empty() { "all equal".to_string() } else { diff.join(", ") }),
    );
    c.need(same(&top["can"], &top_can()), format!("{tag}: top's can: {}", top["can"]));
    let fb = recs.get("files").cloned().unwrap_or(json!({}));
    c.need(
        fb["root"] == "." && fb["allow"] == json!(["data"]),
        format!("{tag}: the file_bridge record (root, allow): {}", json!({"root": fb["root"], "allow": fb["allow"]})),
    );
    let rf = hk.send("kernel", json!({"type": "reflect", "tree": "none"})).await?;
    c.need(
        rf.is_object() && rf["id"] == hk.root_id.as_str() && rf.get("guid").is_none(),
        format!("{tag}: rest's root reflect carries no guid (operator only): {}", short(&rf, 200)),
    );
    let got = listed(hk).await?;
    let want_f = want_files();
    let hit = got.intersection(&want_f).count();
    let mut msg = format!("{tag}: {hit}/{} files listed", want_f.len());
    if got != want_f {
        msg.push_str(&format!(
            ", missing {:?}, extra {:?}",
            want_f.difference(&got).collect::<Vec<_>>(),
            got.difference(&want_f).collect::<Vec<_>>()
        ));
    }
    c.need(got == want_f, msg);
    let mut wrong = Vec::new();
    for i in (0..N).filter(|i| *i != 3) {
        if read_text(hk, &format!("data/f_{i:02}.txt")).await?.as_deref() != Some(file_body(i).as_str()) {
            wrong.push(i);
        }
    }
    c.need(wrong.is_empty(), format!("{tag}: every text file reads back the same (wrong: {wrong:?})"));
    c.need(read_text(hk, "data/sub/deep.txt").await?.as_deref() == Some("deep\n"), format!("{tag}: the nested file reads back"));
    c.need(read_bin(hk).await?.as_deref() == Some(bin().as_slice()), format!("{tag}: the binary file reads back byte for byte"));
    let w = hk.send("top", json!({"type": "work"})).await?;
    c.need(w["runs"].is_i64(), format!("{tag}: top answers a call: {}", w.data));
    let min = exec_ids(hk).await?.into_iter().min();
    c.need(
        min.is_some_and(|m| m > ids_before),
        format!(
            "{tag}: every new execution id is above the last one before the stop (min {} > {ids_before})",
            min.map_or("None".to_string(), |m| m.to_string())
        ),
    );
    Ok(())
}

async fn stop(hk: &mut HostKernel, c: &mut Checks) {
    let code = hk.stop().await;
    c.need(code.is_ok(), format!("the kernel exited (code {})", code.map_or_else(|e| e.to_string(), |c| c.to_string())));
    hk.close().await;
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-reboot-")?;
    let mut c = Checks::new();
    let out = steps(&spec, &work, &mut c).await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &KernelSpec, work: &Path, c: &mut Checks) -> Result<()> {
    let mut hk = HostKernel::boot(spec, work).await?;

    // 1 · build
    let mut top = json!({"parent_id": "rest", "handler_module": "slow_probe.tools", "id": "top"});
    top.as_object_mut().expect("a map").extend(extra().as_object().cloned().expect("a map"));
    create(&hk, c, top).await?;
    for (id, parent) in [("mid", "top"), ("leaf", "mid"), ("gone", "rest"), ("ghost", "rest")] {
        create(&hk, c, json!({"parent_id": parent, "handler_module": "slow_probe.tools", "id": id})).await?;
    }
    // the line names `ghost`, so it is written once `ghost` exists
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": "top", "can": top_can()})).await?;
    c.need(r["updated"] == true, format!("update_agent top can=TOP_CAN: {}", short(&r, 200)));
    create_files(&hk, c).await?;
    for i in 0..N {
        let r = hk.send("files", json!({"type": "write", "path": format!("data/f_{i:02}.txt"), "bytes": file_body(i)})).await?;
        if truthy(&r["error"]) {
            c.need(false, format!("write f_{i:02}: {}", r.data));
        }
    }
    let r = hk.send("files", json!({"type": "write", "path": "data/sub/deep.txt", "bytes": "deep\n"})).await?;
    c.need(!truthy(&r["error"]), format!("write into a new subdirectory: {}", short(&r, 200)));
    let r = hk.send_blob("files", json!({"type": "write_stream", "path": "data/blob.bin", "truncate": true}), "bytes", &bin()).await?;
    c.need(!truthy(&r["error"]), format!("write_stream raw bytes: {}", short(&r, 200)));
    let r = hk.send("files", json!({"type": "delete", "path": "data/f_03.txt"})).await?;
    c.need(r["deleted"] == true, format!("delete a file: {}", short(&r, 200)));
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": "top", "note": "second"})).await?;
    c.need(!truthy(&r["error"]), format!("update_agent top note=second: {}", short(&r, 200)));
    let r = hk.send(&hk.root_id, json!({"type": "delete_agent", "id": "gone"})).await?;
    c.need(!truthy(&r["error"]), format!("delete_agent gone: {}", short(&r, 200)));
    let lt = hk.send("top", json!({"type": "work"})).await?;
    c.need(lt["runs"].is_i64(), format!("top answers before the stop: {}", lt.data));

    // 2 · an agent reboot in one process — the store keeps its rows, the disk its files
    let rows: Vec<Value> = (0..N)
        .map(|i| json!({"role": if i % 2 == 0 { "user" } else { "assistant" }, "content": format!("message {i}")}))
        .collect();
    let planted = plant(&hk, work, &rows).await?;
    let before = ghost_rows(&hk).await?;
    c.need(before.len() == N, format!("{}/{N} rows planted under ghost", before.len()));
    let r = hk.send(&hk.root_id, json!({"type": "delete_agent", "id": "ghost", "keep_memory": true})).await?;
    c.need(!truthy(&r["error"]), format!("delete_agent ghost: {}", short(&r, 200)));
    let ids_of = |rs: &[Value]| rs.iter().map(|x| x["id"].as_i64().unwrap_or(-1)).collect::<Vec<_>>();
    let kept = ghost_rows(&hk).await?;
    c.need(ids_of(&kept) == planted, format!("after delete_agent ghost: {}/{N} rows still in the store", kept.len()));
    create(&hk, c, json!({"parent_id": "rest", "handler_module": "slow_probe.tools", "id": "ghost"})).await?;
    let again = ghost_rows(&hk).await?;
    let content = |rs: &[Value]| rs.iter().map(|x| x["content"].clone()).collect::<Vec<_>>();
    c.need(
        ids_of(&again) == planted && content(&again) == content(&before),
        format!("ghost re-created on the same id: {}/{N} rows, same ids and content", again.len()),
    );
    // no line outlives its target: the one on the deleted `ghost` went, and is written anew
    let had = records(&hk, c).await?.get("top").map_or(Value::Null, |r| r["can"].clone());
    c.need(!truthy(&had["ghost"]), format!("the delete of ghost took top's line on it: {had}"));
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": "top", "can": top_can()})).await?;
    c.need(r["updated"] == true, format!("top's line on the new ghost: {}", short(&r, 200)));
    let r = hk.send(&hk.root_id, json!({"type": "delete_agent", "id": "files"})).await?;
    c.need(!truthy(&r["error"]), format!("delete_agent files: {}", short(&r, 200)));
    create_files(&hk, c).await?;
    let got = listed(&hk).await?;
    let want_f = want_files();
    c.need(
        got == want_f,
        format!("files re-created on the same root: {}/{} files listed", got.intersection(&want_f).count(), want_f.len()),
    );

    let ids_before = max_exec_id(&hk).await?;
    c.need(ids_before > 0, format!("the ledger names executions before the stop (max id {ids_before})"));

    // 3 · stop, boot the same directory
    stop(&mut hk, c).await;
    let on_disk: BTreeSet<String> = oslayer::walk(&work.join(".fantastic"))
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|f| f == "agent.yaml"))
        .filter_map(|p| p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()))
        .collect();
    c.need(
        ["top", "mid", "leaf", "files", "ghost"].iter().all(|i| on_disk.contains(*i)) && !on_disk.contains("gone"),
        format!("records on disk after the stop: {on_disk:?}"),
    );
    let guid = disk_guid(work);
    c.need(guid.is_some(), format!("the root has a guid in its state folder: {guid:?}"));
    let mut hk = HostKernel::boot(spec, work).await?;
    check_tree(&hk, c, "reboot 1", ids_before).await?;

    // 4 · again, nothing changed in between
    let ids_before = max_exec_id(&hk).await?;
    stop(&mut hk, c).await;
    let g = disk_guid(work);
    c.need(g == guid, format!("reboot 1: the root's guid is the same ({g:?} vs {guid:?})"));
    let mut hk = HostKernel::boot(spec, work).await?;
    check_tree(&hk, c, "reboot 2", ids_before).await?;
    stop(&mut hk, c).await;
    let g = disk_guid(work);
    c.need(g == guid, format!("reboot 2: the root's guid is the same ({g:?} vs {guid:?})"));
    Ok(())
}
