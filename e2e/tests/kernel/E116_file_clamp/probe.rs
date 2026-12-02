//! kernel/file_clamp — file_bridge's clamp and allow list over REST. NO MODEL.
//!
//! The kernel's own `file_bridge` on the PACKAGED rust host, every call through
//! `web_rest`, its `changed` events over the `ws` face (`ws` reaches `fb` by its
//! seeded `rest` line). The bridge serves `box/` (root) and exposes `pub` and `bin`
//! (allow):
//!
//!   1. escapes refused, nothing leaked: `..` out of the root, `..` to an unexposed
//!      sibling, absolute paths (outside and inside the running dir);
//!   2. symlinks: a link inside `pub` pointing OUT of the root, or to an unexposed file
//!      inside it, serves nothing (read, read_stream, list hides it); a link staying
//!      inside the exposed area serves;
//!   3. writes never follow a link out: write / append / write_stream through a link
//!      to outside the root or to an unexposed file are refused and the target is
//!      untouched — also after a regular file was SWAPPED for such a link;
//!   4. an atomic write leaves no temp file behind;
//!   5. `allow` is read LIVE: update_agent narrows it, the next call obeys; widened
//!      again, the next call serves;
//!   6. watch_path honours `allow` live: a watched dir dropped from `allow` reports
//!      nothing more while a still-exposed one keeps reporting; an unexposed path
//!      cannot be watched;
//!   7. binary: write_stream / read_stream carry raw bytes (all 256 values, several
//!      chunks) and the disk holds exactly them; `read` refuses a binary file.

use fantastic_e2e::host::{ensure_runtime, runtime, Call, HostKernel};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::ws::{self, Reply};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "file_clamp", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const SECRET: &str = "secret-in-root-not-exposed";
const OUTSIDE: &str = "outside-the-root-but-in-the-running-dir";
const FOREIGN: &str = "foreign-file-outside-the-running-dir";
const CHUNK: usize = 65536;

/// 153600 bytes, every value, three 64 KiB chunks.
fn blob() -> Vec<u8> {
    (0..600).flat_map(|_| 0u8..=255).collect()
}

/// `f()` until it holds, bounded; says so on a timeout.
async fn poll<F, Fut>(what: &str, step: f64, mut f: F) -> Result<bool>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool>>,
{
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if f().await? {
            return Ok(true);
        }
        if Instant::now() > end {
            println!("  .. timed out waiting for {what}");
            return Ok(false);
        }
        // NO EVENT: the ws watch and the disk watcher come up with no mark; the write is repeated until one lands
        tokio::time::sleep(Duration::from_secs_f64(step)).await;
    }
}

struct Fb<'a> {
    hk: &'a HostKernel,
}

impl Fb<'_> {
    async fn call(&self, payload: Value, blob: Option<&[u8]>) -> Result<Reply> {
        let opts = Call { timeout: Some(Duration::from_secs(60)), blob: blob.map(|b| ("bytes", b)), ..Call::default() };
        let r = self.hk.call("fb", payload, &opts).await?;
        Ok(if r.is_object() { r } else { Reply::json(json!({"error": format!("non-dict reply {}", r.data)})) })
    }

    async fn send(&self, payload: Value) -> Result<Reply> {
        self.call(payload, None).await
    }
}

/// The whole reply as text, its bytes too (each byte as one char, latin-1).
fn whole(r: &Reply) -> String {
    let mut txt = r.data.to_string();
    if let Some(b) = &r.bytes {
        txt.extend(b.iter().map(|&x| char::from(x)));
    }
    txt
}

/// A refusal (a `reason`), and none of `leaks` anywhere in the reply — its bytes too.
fn refused(r: &Reply, leaks: &[&str]) -> bool {
    let txt = whole(r);
    truthy(&r["reason"]) && !leaks.iter().any(|s| txt.contains(s))
}

fn texts(r: &Value) -> Vec<String> {
    r["lines"].as_array().into_iter().flatten().map(|x| x["text"].as_str().unwrap_or("").to_string()).collect()
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-file-clamp-")?;
    let foreign_dir = oslayer::mkdtemp("e2e-file-clamp-foreign-")?;
    let mut c = Checks::new();
    let out = async {
        let foreign = foreign_dir.join("foreign.txt");
        std::fs::write(&foreign, FOREIGN)?;
        let bx = work.join("box");
        std::fs::create_dir_all(bx.join("pub"))?;
        std::fs::create_dir(bx.join("bin"))?;
        std::fs::write(bx.join("pub/a.txt"), "alpha\nbeta\n")?;
        std::fs::write(bx.join("bin/b.txt"), "bee\n")?;
        std::fs::write(bx.join("secret.txt"), SECRET)?;
        std::fs::write(work.join("outside.txt"), OUTSIDE)?;
        oslayer::symlink(&foreign, &bx.join("pub/out_link"))?; // out of the root (and the running dir)
        oslayer::symlink(Path::new("../secret.txt"), &bx.join("pub/in_link"))?; // inside the root, unexposed
        oslayer::symlink(Path::new("a.txt"), &bx.join("pub/ok_link"))?; // stays inside the exposed area
        let mut hk = HostKernel::boot(&spec, &work).await?;
        let r = steps(&hk, &work, &bx, &foreign, &mut c).await;
        hk.close().await;
        r
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&foreign_dir);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, work: &Path, bx: &Path, foreign: &Path, c: &mut Checks) -> Result<()> {
    let fb = Fb { hk };
    let root = hk.root_id.as_str();
    let allow = move |paths: Value| async move { hk.send(root, json!({"type": "update_agent", "id": "fb", "allow": paths})).await };

    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "fb",
                               "root": "box", "allow": ["pub", "bin"]})).await?;
    c.need(rec["id"] == "fb", format!("create fb: {}", short(&rec, 200)));
    let r = fb.send(json!({"type": "read", "path": "pub/a.txt"})).await?;
    c.need(texts(&r) == ["alpha", "beta"], format!("an exposed file reads: {}", short(&r, 160)));

    // 1 · escapes
    for p in ["../outside.txt", "pub/../../outside.txt", "pub/../../../../etc/hosts"] {
        let r = fb.send(json!({"type": "read", "path": p})).await?;
        c.need(refused(&r, &[OUTSIDE, "localhost"]), format!("`..` out of the root refused: {p} → {}", short(&r, 140)));
    }
    let r = fb.send(json!({"type": "read", "path": "pub/../secret.txt"})).await?;
    c.need(refused(&r, &[SECRET]) && r["reason"] == "not_found", format!("`..` to an unexposed sibling is not_found: {}", short(&r, 140)));
    let abs: [PathBuf; 3] = [PathBuf::from("/etc/hosts"), work.join("outside.txt"), bx.join("pub/a.txt")];
    for p in &abs {
        let r = fb.send(json!({"type": "read", "path": p.to_string_lossy()})).await?;
        c.need(refused(&r, &[OUTSIDE, "localhost", "alpha"]),
               format!("an absolute path is refused: {} → {}", p.display(), short(&r, 140)));
    }
    let r = fb.send(json!({"type": "read_stream", "path": "../outside.txt"})).await?;
    c.need(refused(&r, &[OUTSIDE]), format!("read_stream `..` refused: {}", short(&r, 140)));
    let r = fb.send(json!({"type": "write", "path": "../escaped.txt", "bytes": "x"})).await?;
    c.need(refused(&r, &[]) && !work.join("escaped.txt").exists(), format!("write `..` refused, nothing written: {}", short(&r, 140)));
    let r = fb.send(json!({"type": "write", "path": work.join("abs.txt").to_string_lossy(), "bytes": "x"})).await?;
    c.need(refused(&r, &[]) && !work.join("abs.txt").exists(),
           format!("write to an absolute path refused, nothing written: {}", short(&r, 140)));

    // 2 · symlinks on read
    for (p, leak) in [("pub/out_link", FOREIGN), ("pub/in_link", SECRET)] {
        let r = fb.send(json!({"type": "read", "path": p})).await?;
        c.need(refused(&r, &[leak]), format!("read through {p} serves nothing: {}", short(&r, 140)));
        let r = fb.send(json!({"type": "read_stream", "path": p})).await?;
        c.need(refused(&r, &[leak]), format!("read_stream through {p} serves nothing: {}", short(&r, 140)));
    }
    let r = fb.send(json!({"type": "read", "path": "pub/ok_link"})).await?;
    c.need(texts(&r) == ["alpha", "beta"], format!("a link inside the exposed area serves: {}", short(&r, 140)));
    let r = fb.send(json!({"type": "list", "path": "pub"})).await?;
    let mut names: Vec<String> = r["files"].as_array().into_iter().flatten()
        .map(|e| e["name"].as_str().unwrap_or("").to_string()).collect();
    names.sort();
    c.need(names.iter().any(|n| n.contains("ok_link")) && !names.iter().any(|n| n.contains("out_link") || n.contains("in_link")),
           format!("list hides links that land outside the list: {names:?}"));

    // 3 · writes never follow a link out
    let secret = bx.join("secret.txt");
    for (p, target, before) in [("pub/out_link", foreign, FOREIGN), ("pub/in_link", secret.as_path(), SECRET)] {
        for (verb, blob) in [("write", None), ("append", None), ("write_stream", Some(&b"PWNED"[..]))] {
            let payload = match blob {
                None => json!({"type": verb, "path": p, "bytes": "PWNED"}),
                Some(_) => json!({"type": verb, "path": p, "truncate": true}),
            };
            let r = fb.call(payload, blob).await?;
            c.need(refused(&r, &[]) && read(target) == before,
                   format!("{verb} through {p} refused, target untouched: {}", short(&r, 120)));
        }
    }
    let swap = bx.join("pub/swap.txt");
    let r = fb.send(json!({"type": "write", "path": "pub/swap.txt", "bytes": "v1"})).await?;
    c.need(r["size"] == 2, format!("a regular write: {}", short(&r, 120)));
    std::fs::remove_file(&swap)?;
    oslayer::symlink(foreign, &swap)?;
    let r = fb.send(json!({"type": "write", "path": "pub/swap.txt", "bytes": "v2"})).await?;
    c.need(refused(&r, &[]) && read(foreign) == FOREIGN && swap.is_symlink(),
           format!("a write after the file was swapped for an outward link is refused: {}", short(&r, 120)));
    std::fs::remove_file(&swap)?;
    oslayer::symlink(Path::new("../secret.txt"), &swap)?;
    let r = fb.send(json!({"type": "write", "path": "pub/swap.txt", "bytes": "v3"})).await?;
    c.need(refused(&r, &[]) && read(&secret) == SECRET, format!("…and for a link to an unexposed file: {}", short(&r, 120)));
    std::fs::remove_file(&swap)?;

    // 4 · atomic writes leave nothing behind
    for i in 0..5 {
        fb.send(json!({"type": "write", "path": "pub/doc.txt", "bytes": format!("version {i}\n").repeat(2000)})).await?;
    }
    let r = fb.send(json!({"type": "write", "path": "pub/deep/new/doc.txt", "bytes": "nested\n"})).await?;
    c.need(r["size"] == 7, format!("a write creates its parent dirs: {}", short(&r, 120)));
    let leftovers: Vec<String> = oslayer::walk(bx).iter()
        .filter(|p| p.file_name().map(|n| n.to_string_lossy().to_string())
            .is_some_and(|n| n.contains(".tmp") || n.starts_with('.')))
        .map(|p| p.strip_prefix(bx).unwrap_or(p).display().to_string()).collect();
    c.need(leftovers.is_empty() && read(&bx.join("pub/doc.txt")) == "version 4\n".repeat(2000),
           format!("atomic writes leave no temp file: {leftovers:?}"));

    // 5 · `allow` is read live
    let r = allow(json!(["pub"])).await?;
    c.need(r["updated"] == true, format!("update_agent allow=[pub]: {}", short(&r, 120)));
    let r = fb.send(json!({"type": "read", "path": "bin/b.txt"})).await?;
    c.need(r["reason"] == "not_found" && !whole(&r).contains("bee"),
           format!("the next call obeys the narrowed list: {}", short(&r, 140)));
    let r = fb.send(json!({"type": "write", "path": "bin/new.txt", "bytes": "x"})).await?;
    c.need(refused(&r, &[]) && !bx.join("bin/new.txt").exists(), format!("…writes too: {}", short(&r, 140)));
    allow(json!(["pub", "bin"])).await?;
    let r = fb.send(json!({"type": "read", "path": "bin/b.txt"})).await?;
    c.need(texts(&r) == ["bee"], format!("widened again, the next call serves: {}", short(&r, 140)));
    let r = hk.send(root, json!({"type": "update_agent", "id": "fb", "allow": ["../x"]})).await?;
    c.need(truthy(&r["error"]) && r["updated"] != true,
           format!("update_agent refuses an allow entry that climbs out: {}", short(&r, 140)));

    // 6 · watch_path honours `allow` live
    let seen = ws::collect(hk.port, "fb");
    let r = fb.send(json!({"type": "watch_path", "path": "secret.txt"})).await?;
    c.need(r["reason"] == "not_found", format!("an unexposed path cannot be watched: {}", short(&r, 140)));
    for p in ["pub", "bin"] {
        let r = fb.send(json!({"type": "watch_path", "path": p})).await?;
        c.need(r["watching"] == p, format!("watch_path {p}: {}", short(&r, 140)));
    }
    let changed = |path: &str| seen.snapshot().iter().any(|e| e["type"] == "changed" && e["path"] == path);
    let stamp = || format!("{:?}", std::time::SystemTime::now());
    // The ws watch and the disk watcher come up async: write until one lands.
    let w1 = bx.join("pub/w1.txt");
    let got = poll("a changed event for pub/w1.txt", 0.3, || {
        let ok = std::fs::write(&w1, stamp()).is_ok() && changed("pub/w1.txt");
        async move { Ok(ok) }
    }).await?;
    c.need(got, "a watched exposed dir reports a change");
    let ev = seen.snapshot().into_iter().find(|e| e["path"] == "pub/w1.txt").unwrap_or(json!({}));
    c.need(ev["kind"] == "added" || ev["kind"] == "modified", format!("changed event shape: {ev}"));
    let r = allow(json!(["bin"])).await?;
    c.need(r["updated"] == true, format!("update_agent allow=[bin]: {}", short(&r, 120)));
    std::fs::write(bx.join("pub/w2.txt"), "hidden now")?;
    let marker = bx.join("bin/marker.txt");
    let got = poll("a changed event for bin/marker.txt", 0.3, || {
        let ok = std::fs::write(&marker, stamp()).is_ok() && changed("bin/marker.txt");
        async move { Ok(ok) }
    }).await?;
    c.need(got, "the still-exposed watched dir keeps reporting");
    c.need(!changed("pub/w2.txt"), "a watched dir dropped from `allow` reports nothing more");
    allow(json!(["pub", "bin"])).await?;

    // 7 · binary round trip, raw bytes
    let data = blob();
    for (i, chunk) in data.chunks(CHUNK).enumerate() {
        let off = i * CHUNK;
        let r = fb.call(json!({"type": "write_stream", "path": "bin/blob.bin", "truncate": off == 0}), Some(chunk)).await?;
        c.need(r["written"].as_u64() == Some(chunk.len() as u64) && r["offset"].as_u64() == Some(off as u64),
               format!("write_stream chunk @{off}: {}", short(&r, 120)));
    }
    c.need(std::fs::read(bx.join("bin/blob.bin")).unwrap_or_default() == data, "the disk holds exactly the bytes sent");
    let (mut got, mut off, mut eof, mut n) = (Vec::new(), json!(0), false, 0);
    while !eof && n < 20 {
        let r = fb.send(json!({"type": "read_stream", "path": "bin/blob.bin", "offset": off})).await?;
        let Some(b) = &r.bytes else {
            c.need(false, format!("read_stream returns raw bytes: {}", short(&r, 160)));
            break;
        };
        got.extend_from_slice(b);
        off = r["next_offset"].clone();
        eof = r["eof"] == true;
        n += 1;
        if r["size"].as_u64() != Some(data.len() as u64) {
            c.need(false, format!("read_stream size: {}", r["size"]));
            break;
        }
    }
    c.need(got == data && n == 3, format!("read_stream round trip: {} bytes in {n} chunks", got.len()));
    let r = fb.send(json!({"type": "read_stream", "path": "bin/blob.bin", "offset": 300, "length": 10})).await?;
    c.need(r.bytes.as_deref() == Some(&data[300..310]) && r["next_offset"] == 310 && r["eof"] == false,
           format!("read_stream at an offset: {}", short(&r, 160)));
    let r = fb.send(json!({"type": "read", "path": "bin/blob.bin"})).await?;
    c.need(r["reason"] == "bad_arg", format!("`read` refuses a binary file: {}", short(&r, 140)));
    Ok(())
}
