//! kernel/file_agents — the file and folder AGENTS over a file_bridge. NO MODEL.
//!
//! Why whole product: file and folder view agents open over a real directory through REST and their live events arrive over the ws face as files change on disk.
//!
//! The kernel's own `file_bridge` (root `box/`, `allow: [docs, top.txt]`) on the packaged
//! rust host, every call over `web_rest`, the live events over the `ws` face. A file or a
//! folder is a VIEW AGENT of the bridge (`open_view`), one agent per path, under the ids the
//! harness chooses; the views live under `fb`, in `rest`'s tree, so the ws leg watches them
//! by its seeded `rest` line:
//!
//!   1. `open_view` makes a file view and a folder view under the ids the harness chose,
//!      and a second open of the same path is the same agent (`created: false`); a path the
//!      bridge does not expose, a `..` or an absolute path is refused and makes no agent;
//!   2. the file view reads and writes its own path against the version read: a write
//!      with the current version lands, a stale one is refused and the disk is untouched;
//!      a file view names no other path (refused, nothing of it leaks);
//!   3. the folder view lists inside its folder and refuses a climb out of it; `reveal`
//!      shows the folders on the way down, and says `not_found` for what is not there;
//!   4. `watch` arms a view's relay on its bridge, once: the second `watch` of the same
//!      view is the same relay, not a second one;
//!   5. LIVE, over the ws face: a file view emits `changed` after an on-disk edit; a folder
//!      view emits `added` and then `removed` for an entry made and deleted in it.
//!   6. a write of 8 MiB over `web_rest` gives its result, three times (#1400): the call is
//!      mirrored to the socket that watches the `rest` leg and fills its queue of live
//!      events, and the settle behind it still arrives; so does the refusal of a write of
//!      that size the file view refuses at once.
//!
//! The canvas drop and the TUI's views are the page's; this probe pins the kernel contract
//! they both stand on.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::ws::{Next, WsWatcher};
use fantastic_e2e::{oslayer, Result};
use futures_util::stream::{Stream, StreamExt};
use serde_json::{json, Value};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "file_agents", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const SECRET: &str = "secret-in-root-not-exposed";
const TOP: &str = "top-level-content-not-exposed";
/// The view ids the harness chooses (under `fb`: the ws leg's `rest` line reaches them).
const FILE_VIEW: &str = "e123-file";
const FOLDER_VIEW: &str = "e123-folder";

type Events = Pin<Box<dyn Stream<Item = std::result::Result<Value, String>> + Send>>;

#[derive(Default)]
struct Seen {
    events: Vec<Value>,
    error: Option<String>,
    ready: bool,
}

/// `aid`'s events over the ws face, collected in a background task.
///
/// `ready` is set once the connect attempt is over, which is after the `watch` frame is
/// WRITTEN, not after the server has registered it: the ws face acks a successful watch
/// with nothing (only a refusal comes back, as an `error` frame). So an edit made right
/// after `ready` can still race the registration; a watch that registers too late misses
/// the edit and the probe fails it as a missing event, it never passes on a count of zero.
///
/// Any failure is kept in `error`, and `wait_count` and `events` raise it: a connect
/// failure, an error from the event stream, or the stream ending while the probe still
/// watches (a dropped socket reads as end-of-stream, not as an error).
struct Watch {
    state: Arc<Mutex<Seen>>,
    /// Woken on each change of `state` (ready, an event, an error): the waits move on it.
    woke: Arc<tokio::sync::Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Watch {
    fn start(port: u16, aid: &str) -> Self {
        let aid = aid.to_string();
        Self::from_connect(aid.clone(), async move {
            let w = WsWatcher::connect(port, &aid, false).await.map_err(|e| e.to_string())?;
            let s: Events = Box::pin(futures_util::stream::unfold(w, |mut w| async move {
                loop {
                    match w.next_event(Duration::from_secs(1)).await {
                        Next::Event(ev) => return Some((Ok(ev), w)),
                        Next::Quiet => {}
                        Next::Closed => return None,
                    }
                }
            }));
            Ok(s)
        })
    }

    fn from_connect(aid: String, connect: impl Future<Output = std::result::Result<Events, String>> + Send + 'static) -> Self {
        let state = Arc::new(Mutex::new(Seen::default()));
        let woke = Arc::new(tokio::sync::Notify::new());
        let (st, wk) = (state.clone(), woke.clone());
        let task = tokio::spawn(async move {
            let mut stream = match connect.await {
                Ok(s) => s,
                Err(e) => {
                    let mut g = st.lock().expect("watch");
                    g.error = Some(e);
                    g.ready = true;
                    drop(g);
                    wk.notify_waiters();
                    return;
                }
            };
            st.lock().expect("watch").ready = true;
            wk.notify_waiters();
            while let Some(item) = stream.next().await {
                let mut g = st.lock().expect("watch");
                match item {
                    Ok(ev) => g.events.push(ev),
                    Err(e) => {
                        g.error = Some(e);
                        drop(g);
                        wk.notify_waiters();
                        return;
                    }
                }
                drop(g);
                wk.notify_waiters();
            }
            st.lock().expect("watch").error = Some(format!("ws watch of {aid} ended: the socket closed"));
            wk.notify_waiters();
        });
        Self { state, woke, task }
    }

    async fn ready_or_raise(&self) -> Result<()> {
        let end = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            // ARMED BEFORE THE READ: a change between the read and the wait still wakes it
            let woke = self.woke.notified();
            tokio::pin!(woke);
            woke.as_mut().enable();
            {
                let g = self.state.lock().expect("watch");
                if g.ready {
                    return g.error.clone().map_or(Ok(()), |e| Err(e.into()));
                }
            }
            if tokio::time::timeout_at(end, woke).await.is_err() {
                return Err("the ws watch did not connect in 60 s".into());
            }
        }
    }

    fn events(&self) -> Result<Vec<Value>> {
        let g = self.state.lock().expect("watch");
        g.error.clone().map_or_else(|| Ok(g.events.clone()), |e| Err(e.into()))
    }

    fn count(&self, pred: impl Fn(&Value) -> bool) -> usize {
        self.state.lock().expect("watch").events.iter().filter(|e| pred(e)).count()
    }

    /// True once `n` events match `pred`, false when `timeout` passes first. A failed
    /// watch raises its error here instead of waiting out the bound.
    async fn wait_count(&self, pred: impl Fn(&Value) -> bool, n: usize, timeout: Duration) -> Result<bool> {
        let end = tokio::time::Instant::now() + timeout;
        loop {
            // ARMED BEFORE THE READ: an event filed between the read and the wait still wakes it
            let woke = self.woke.notified();
            tokio::pin!(woke);
            woke.as_mut().enable();
            {
                let g = self.state.lock().expect("watch");
                if g.events.iter().filter(|e| pred(e)).count() >= n {
                    return Ok(true);
                }
                if let Some(e) = &g.error {
                    return Err(e.clone().into());
                }
            }
            if tokio::time::timeout_at(end, woke).await.is_err() {
                return Ok(false);
            }
        }
    }

    async fn wait_for(&self, pred: impl Fn(&Value) -> bool, timeout: Duration) -> Result<bool> {
        self.wait_count(pred, 1, timeout).await
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const BOUND: Duration = Duration::from_secs(30);

async fn fb(hk: &HostKernel, payload: Value, target: &str) -> Result<Value> {
    Ok(hk.send_timeout(target, payload, Duration::from_secs(60)).await?.data)
}

/// A refusal (a `reason`), and none of `leaks` anywhere in the reply.
fn refused(r: &Value, leaks: &[&str]) -> bool {
    let txt = r.to_string();
    truthy(&r["reason"]) && !leaks.iter().any(|s| txt.contains(s))
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-file-agents-")?;
    let boxd = work.join("box");
    std::fs::create_dir_all(boxd.join("docs/sub"))?;
    std::fs::write(boxd.join("docs/a.md"), "alpha\nbeta\n")?;
    std::fs::write(boxd.join("docs/sub/b.txt"), "bee\n")?;
    std::fs::write(boxd.join("top.txt"), TOP)?;
    std::fs::write(boxd.join("secret.txt"), SECRET)?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let r = steps(&hk, &boxd, &mut c).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

/// A LARGE WRITE OVER REST GIVES ITS RESULT (#1400). A REST call answers with an ack and its
/// result is the settle the `rest` leg tells on its own stream; the harness reads it as a
/// page does, over a socket that watches the leg. The call is mirrored to that socket too,
/// and a call of 8 MiB fills the socket's queue of live events past its bound: the settle
/// behind it must still arrive. Three writes, each with its result and the file on disk;
/// then a write of the same size the file view refuses at once (a version that is not the
/// file's): its result is ready before the mirrored call has left for the socket, so the
/// settle stands right behind it in the queue.
async fn large_write(hk: &HostKernel, boxd: &Path, c: &mut Checks) -> Result<()> {
    let text = format!("{}\n", &"0123456789abcdef".repeat(4)[..63]).repeat(16384 * 8);
    for n in 1..=3 {
        let _ = std::fs::remove_file(boxd.join("docs/big.txt"));
        let w = hk.send_timeout("fb", json!({"type": "write", "path": "docs/big.txt", "bytes": text}), Duration::from_secs(15)).await;
        let on_disk = std::fs::metadata(boxd.join("docs/big.txt")).map_or(0, |m| m.len());
        let told = match &w {
            Ok(r) => cut(&r.data.to_string(), 160),
            Err(e) => format!("no result: {e}"),
        };
        c.need(w.as_ref().is_ok_and(|r| !truthy(&r.data["error"]) && !truthy(&r.data["reason"])) && on_disk == text.len() as u64,
               format!("a write of {} B over REST, number {n}, gives its result ({on_disk} B on disk): {told}", text.len()));
    }
    let before = read(&boxd.join("docs/a.md"));
    let w = hk.send_timeout(FILE_VIEW, json!({"type": "write", "bytes": text, "if_match": "not-the-version"}), Duration::from_secs(15)).await;
    let told = match &w {
        Ok(r) => cut(&r.data.to_string(), 160),
        Err(e) => format!("no result: {e}"),
    };
    c.need(w.as_ref().is_ok_and(|r| refused(&r.data, &[])) && read(&boxd.join("docs/a.md")) == before,
           format!("a write of {} B the view refuses at once gives its refusal, disk untouched: {told}", text.len()));
    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn steps(hk: &HostKernel, boxd: &Path, c: &mut Checks) -> Result<()> {
    let s = |v: &Value, n: usize| cut(&v.to_string(), n);
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "fb",
                               "root": "box", "allow": ["docs", "top.txt"]})).await?;
    c.need(rec["id"] == "fb", format!("create fb: {}", s(&rec.data, 200)));

    // 1 · open: one agent per path, under the chosen ids
    let f1 = fb(hk, json!({"type": "open_view", "kind": "file", "path": "docs/a.md", "id": FILE_VIEW}), "fb").await?;
    c.need(f1["created"] == true && f1["id"] == FILE_VIEW && f1["kind"] == "file", format!("open a file view under its chosen id: {}", s(&f1, 160)));
    let fid = FILE_VIEW;
    let f2 = fb(hk, json!({"type": "open_view", "kind": "file", "path": "docs/a.md"}), "fb").await?;
    c.need(f2["id"] == fid && f2["created"] == false, format!("a second open of the same file is the same agent: {}", s(&f2, 160)));
    let d1 = fb(hk, json!({"type": "open_view", "kind": "folder", "path": "docs", "id": FOLDER_VIEW}), "fb").await?;
    c.need(d1["created"] == true && d1["kind"] == "folder" && d1["id"] == FOLDER_VIEW, format!("open a folder view under its chosen id: {}", s(&d1, 160)));
    let did = FOLDER_VIEW;
    let d2 = fb(hk, json!({"type": "open_view", "kind": "folder", "path": "docs"}), "fb").await?;
    c.need(d2["id"] == did && d2["created"] == false, "a second open of the folder is the same agent");
    let taken = fb(hk, json!({"type": "open_view", "kind": "file", "path": "top.txt", "id": did}), "fb").await?;
    c.need(taken["reason"] == "exists", format!("a chosen id that is another view's is refused: {}", s(&taken, 140)));
    for (kind, p) in [("file", "secret.txt"), ("file", "../top.txt"), ("file", "/etc/hosts"), ("file", "."), ("dir", "docs")] {
        let r = fb(hk, json!({"type": "open_view", "kind": kind, "path": p}), "fb").await?;
        c.need(refused(&r, &[SECRET, TOP]) && r.get("id").is_none(), format!("open_view {kind} {p:?} refused, no agent made: {}", s(&r, 140)));
    }
    let rf = fb(hk, json!({"type": "reflect"}), fid).await?;
    c.need(rf["kind"] == "file" && rf["path"] == "docs/a.md" && rf["bridge"] == "fb", format!("a file view reflects what it views: {}", s(&rf, 160)));

    // 2 · the file view: its own path, against the version read
    let r = fb(hk, json!({"type": "read"}), fid).await?;
    let texts: Vec<Value> = r["lines"].as_array().into_iter().flatten().map(|x| x["text"].clone()).collect();
    c.need(texts == [json!("alpha"), json!("beta")], format!("the file view reads its file: {}", s(&r, 160)));
    let ver = r["version"].clone();
    let w = fb(hk, json!({"type": "write", "bytes": "alpha2\nbeta\n", "if_match": ver}), fid).await?;
    c.need(w["size"] == 12 && read(&boxd.join("docs/a.md")) == "alpha2\nbeta\n", format!("a write against the version read lands on the disk: {}", s(&w, 160)));
    let stale = fb(hk, json!({"type": "write", "bytes": "lost\n", "if_match": ver}), fid).await?;
    c.need(refused(&stale, &[]) && read(&boxd.join("docs/a.md")) == "alpha2\nbeta\n",
           format!("a write against a version that moved on is refused, disk untouched: {}", s(&stale, 140)));
    let other = fb(hk, json!({"type": "read", "path": "top.txt"}), fid).await?;
    c.need(refused(&other, &[TOP]) && other["reason"] == "unauthorized", format!("the file view names no other path, and leaks none of it: {}", s(&other, 140)));
    let lst = fb(hk, json!({"type": "list"}), fid).await?;
    c.need(!lst["reason"].is_null() && !lst.to_string().contains(TOP), format!("a file view has no listing: {}", s(&lst, 120)));

    // 3 · the folder view: inside its folder
    let lst = fb(hk, json!({"type": "list"}), did).await?;
    let mut names: Vec<String> = lst["files"].as_array().into_iter().flatten().map(|e| e["name"].as_str().unwrap_or("").to_string()).collect();
    names.sort();
    c.need(names == ["a.md", "sub"], format!("the folder view lists its folder: {names:?}"));
    let sub = fb(hk, json!({"type": "list", "path": "docs/sub"}), did).await?;
    let subn: Vec<&Value> = sub["files"].as_array().into_iter().flatten().map(|e| &e["name"]).collect();
    c.need(subn == [&json!("b.txt")], format!("a folder view lists a folder inside it: {}", s(&sub, 140)));
    let up = fb(hk, json!({"type": "list", "path": "../"}), did).await?;
    c.need(refused(&up, &[TOP, SECRET]) && up["reason"] == "unauthorized", format!("a folder view refuses a climb out of its folder: {}", s(&up, 140)));
    let rv = fb(hk, json!({"type": "reveal", "path": "sub/b.txt"}), did).await?;
    c.need(rv["revealed"] == "sub/b.txt" && rv["dirs"] == json!(["sub"]), format!("reveal shows the way down: {}", s(&rv, 160)));
    let nf = fb(hk, json!({"type": "reveal", "path": "nope.txt"}), did).await?;
    c.need(nf["reason"] == "not_found", format!("reveal of nothing is not_found: {}", s(&nf, 120)));

    // 4 · watch: a view arms its relay on the bridge, once
    let wf = fb(hk, json!({"type": "watch"}), fid).await?;
    c.need(wf["relayed"] == false && wf["agent"] == fid, format!("the file view's watch arms its relay: {}", s(&wf, 120)));
    let wf2 = fb(hk, json!({"type": "watch"}), fid).await?;
    c.need(wf2["relayed"] == true, "a second watch of the same view is the same relay");
    let wd = fb(hk, json!({"type": "watch"}), did).await?;
    c.need(wd["relayed"] == false && wd["watching"] == "docs", format!("the folder view's watch arms its own relay: {}", s(&wd, 120)));

    // 5 · live, over the ws face: each watch is subscribed before its one edit, and one
    // edit gives one event, so two opens of one path share one relay with no duplicate.
    // A count is taken only AFTER a marker on the SAME stream: events of one view arrive
    // in order on its one relay and socket, so a second event for an earlier edit lands
    // before the marker does. The file view's marker is a second edit of its own file
    // (two `changed` in all); the folder view's is an `added` for a sibling written after
    // the entry. Another view's stream orders nothing here. LIMIT: a duplicate the disk
    // reports after the marker is not seen; no sleep bounds that window.
    let fw = Watch::start(hk.port, fid);
    let dw = Watch::start(hk.port, did);
    fw.ready_or_raise().await?;
    dw.ready_or_raise().await?;
    let changed = |e: &Value| e["type"] == "changed" && e["path"] == "docs/a.md";
    let entry = |kind: &'static str, name: &'static str| move |e: &Value| e["type"] == kind && e["name"] == name;
    std::fs::write(boxd.join("docs/a.md"), "live\n")?;
    c.need(fw.wait_for(changed, BOUND).await?, "a file view emits `changed` after an on-disk edit");
    std::fs::write(boxd.join("docs/a.md"), "live again\n")?;
    c.need(fw.wait_count(changed, 2, BOUND).await?, "the file view's second edit is its own marker");
    let n = fw.count(changed);
    c.need(n == 2, format!("a file view emits one `changed` per on-disk edit (got {n} for two): {:?}", fw.events()?.iter().take(3).collect::<Vec<_>>()));
    std::fs::write(boxd.join("docs/live.md"), "new\n")?;
    c.need(dw.wait_for(entry("added", "live.md"), BOUND).await?, "a folder view emits `added` for a new entry");
    std::fs::write(boxd.join("docs/marker_b.md"), "m\n")?;
    c.need(dw.wait_for(entry("added", "marker_b.md"), BOUND).await?, "the folder view's second marker follows the entry");
    let n = dw.count(entry("added", "live.md"));
    c.need(n == 1, format!("a folder view emits one `added` for one new entry (got {n}): {:?}", dw.events()?.iter().take(3).collect::<Vec<_>>()));
    std::fs::remove_file(boxd.join("docs/live.md"))?;
    c.need(dw.wait_for(entry("removed", "live.md"), BOUND).await?, "a folder view emits `removed` for a deleted entry");
    std::fs::remove_file(boxd.join("docs/marker_b.md"))?;
    c.need(dw.wait_for(entry("removed", "marker_b.md"), BOUND).await?, "the folder view's marker follows the removal");
    let n = dw.count(entry("removed", "live.md"));
    let evs = dw.events()?;
    c.need(n == 1, format!("a folder view emits one `removed` for one deleted entry (got {n}): {:?}", evs.iter().rev().take(3).collect::<Vec<_>>()));
    c.need(evs.iter().all(|e| e["path"].as_str().unwrap_or("").starts_with("docs")), "a folder view's events name only its folder's entries");
    // 6 · a large write over REST gives its result
    large_write(hk, boxd, c).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(connect: std::result::Result<(), &str>, evs: Vec<std::result::Result<Value, String>>) -> Watch {
        let connect = connect.map_err(str::to_string);
        Watch::from_connect("x".into(), async move {
            connect?;
            let s: Events = Box::pin(futures_util::stream::iter(evs));
            Ok(s)
        })
    }

    #[tokio::test]
    async fn connect_failure_raises_everywhere() {
        let w = watch(Err("refused"), vec![]);
        assert!(w.ready_or_raise().await.is_err());
        assert!(w.events().is_err());
        assert!(w.wait_for(|_| true, Duration::from_millis(10)).await.is_err());
    }

    #[tokio::test]
    async fn mid_stream_error_keeps_events_and_raises() {
        let w = watch(Ok(()), vec![Ok(json!({"type": "a"})), Err("boom".into())]);
        assert!(w.wait_for(|e| e["type"] == "a", Duration::from_secs(5)).await.unwrap());
        assert_eq!(w.count(|_| true), 1);
        assert!(w.events().is_err());
        assert!(w.wait_for(|e| e["type"] == "never", Duration::from_millis(10)).await.is_err());
    }

    #[tokio::test]
    async fn stream_end_is_a_connection_error() {
        let w = watch(Ok(()), vec![Ok(json!({"type": "a"})), Ok(json!({"type": "a"}))]);
        assert!(w.wait_count(|_| true, 2, Duration::from_secs(5)).await.unwrap());
        assert!(w.events().is_err());
        assert!(w.wait_for(|_| false, Duration::from_millis(10)).await.is_err());
        assert!(w.wait_count(|_| true, 3, Duration::from_millis(10)).await.is_err());
    }
}
