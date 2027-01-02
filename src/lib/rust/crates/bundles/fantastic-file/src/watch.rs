//! Watching paths.
//!
//! `watch_path {path}` puts an EXPOSED file or directory under a disk watcher
//! (`notify` — native events: FSEvents / inotify / kqueue): any change to it, by
//! any writer (this bridge, an editor, another process), is emitted on this
//! bridge's own inbox as `{type: changed, path, kind}`. A caller receives them by
//! WATCHING this bridge. A file is watched through its parent directory, so an
//! editor's atomic save (a temp file renamed over) is seen. Each path is held per
//! caller; the disk watch stops when no caller holds any path. RAM only.
//!
//! THE BRIDGE'S OWN RECORD MOVES THE WATCH: while a path is held, the watch hears the
//! kernel's `updated` of this bridge. Another `root` arms the held paths in the new folder,
//! and another `allow` judges them again; what is no longer shown is `deleted`, what is
//! shown now is `added`, so whoever follows the bridge reads its folders again.
//!
//! A path that does not exist yet is held as pending. Its nearest existing
//! folder is watched (non-recursively) and the watch moves down the tree as each
//! folder appears. After every batch of events, and after every re-arm, the
//! pending paths are checked on disk, so an `added` is reported even when the
//! OS did not deliver the create event (inotify does not replay the events of a
//! folder that is created before its watch is in place). FSEvents starts
//! delivering a moment after its stream is created, so on macOS a write made the
//! instant a watch is (re-)armed can be missed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use fantastic_bundle::quote_str;
use fantastic_kernel::{refusal as rf, Agent, AgentId, Kernel, SubscriberToken};
use notify::event::{EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};

use crate::{views, At};

/// A burst of disk events (an editor's save) inside this window is one `changed`
/// per path.
const DEBOUNCE: Duration = Duration::from_millis(50);

/// What a path looked like on disk when it was last judged: enough to tell the
/// same file changed (size, times) from a different file at the same path (a
/// new inode: an atomic save, a restore, a copy over). The platform's event
/// names are not used for this, because a replayed event can carry a stale name.
#[derive(Debug, Clone, PartialEq)]
struct Stamp {
    ino: u64,
    ctime_ns: i128,
    mtime_ns: i128,
    size: u64,
}

/// What a watch hears: an event of the disk, or a write to its bridge's own record.
enum Heard {
    Disk(notify::Event),
    Record,
}

/// Does the lifecycle event `ev` change what bridge `id` shows: its `root` or its `allow`?
fn moves(ev: &Value, id: &str) -> bool {
    let is = |k: &str, v: &str| ev.get(k).and_then(Value::as_str) == Some(v);
    is("agent_id", id)
        && is("kind", "updated")
        && ev
            .get("changed")
            .and_then(Value::as_array)
            .is_some_and(|c| c.iter().any(|k| k == "root" || k == "allow"))
}

/// The kernel's lifecycle tap of one watch: it goes with the watch's task.
struct Tap {
    kernel: Weak<Kernel>,
    token: SubscriberToken,
}

impl Drop for Tap {
    fn drop(&mut self) {
        if let Some(k) = self.kernel.upgrade() {
            k.remove_state_subscriber(self.token);
        }
    }
}

/// What bridge `me` shows now, by its record.
fn shows(kernel: &Kernel, me: &AgentId) -> Shown {
    let Some(a) = kernel.resolve_target(me.as_str()) else {
        return (None, Vec::new());
    };
    let meta = a.record().meta;
    (
        crate::clamp_root(&meta, kernel, &a.root_path).ok(),
        crate::allow_list(&meta),
    )
}

/// The stamp of the path now, or `None` when nothing is there.
#[cfg(unix)]
fn stamp_of(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let md = std::fs::metadata(path).ok()?;
    Some(Stamp {
        ino: md.ino(),
        ctime_ns: i128::from(md.ctime()) * 1_000_000_000 + i128::from(md.ctime_nsec()),
        mtime_ns: i128::from(md.mtime()) * 1_000_000_000 + i128::from(md.mtime_nsec()),
        size: md.size(),
    })
}

/// The stamp of the path now. The identity is the volume's file index, read from
/// an open handle (a directory is opened with backup semantics so it can be read
/// too). The times are the last write time: the handle API does not give a
/// change time here, so a metadata-only change on Windows is not seen.
#[cfg(windows)]
fn stamp_of(path: &Path) -> Option<Stamp> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let md = std::fs::metadata(path).ok()?;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is a valid out-parameter,
    // and the handle is open for the duration of the call.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `f` owns a live handle; `info` is a valid, writable struct.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) } == 0 {
        return None;
    }
    let ino = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    // FILETIME: 100 ns ticks; the same value stands for both times here.
    let written = i128::from(md.last_write_time()) * 100;
    Some(Stamp {
        ino,
        ctime_ns: written,
        mtime_ns: written,
        size: md.file_size(),
    })
}

/// The judgement of one path between its last stamp and its stamp now.
/// A different inode is `added` (a new file at the
/// path); the same inode with any other field changed is `modified`; the same
/// stamp, or no file either time, is no change.
fn judge(last: Option<&Stamp>, now: Option<&Stamp>) -> Option<&'static str> {
    match (last, now) {
        (None, None) => None,
        (None, Some(_)) => Some("added"),
        (Some(_), None) => Some("deleted"),
        (Some(a), Some(b)) if a.ino != b.ino => Some("added"),
        (Some(a), Some(b)) if a == b => None,
        (Some(_), Some(_)) => Some("modified"),
    }
}

/// Each watched path and who holds it.
type Paths = BTreeMap<String, BTreeSet<String>>;

/// What a bridge shows: its folder (`None` when it names none it may serve) and its `allow`.
type Shown = (Option<PathBuf>, Vec<String>);

/// What the followers of one bridge were told last. Each change of the holds arms a new disk
/// watch beside the old one, which still tells what it heard: both judge against this one, so a
/// change is told once and none is lost between them (#1424).
#[derive(Default)]
struct Told {
    shown: Option<Shown>,
    /// The held paths `stamps` is kept for.
    norms: BTreeSet<String>,
    /// What each path looked like when it was last judged.
    stamps: HashMap<String, Stamp>,
}

/// What one bridge holds: its watched paths, the live
/// watcher (dropping it ends its task: the task keeps only a `Weak` to it), and the
/// holders let go of as they were deleted.
#[derive(Default)]
struct Held {
    paths: Paths,
    /// The same, for the tasks that tell the changes: one may still judge what it heard, or its
    /// first look, when a path is let go.
    now: Arc<Mutex<Paths>>,
    told: Arc<Mutex<Told>>,
    watcher: Option<Arc<Mutex<RecommendedWatcher>>>,
    gone: Gone,
}

/// The agents deleted while a call of theirs may still be on its way: each id with the
/// agent it named when it was marked. A mark lasts while its id still names that agent
/// (an agent's delete hook runs before the kernel unregisters it); once the id names no
/// agent, or another one, the mark is dropped.
#[derive(Default)]
pub(crate) struct Gone(HashMap<String, Weak<Agent>>);

impl Gone {
    /// `agent` is being deleted.
    pub(crate) fn mark(&mut self, agent: &Arc<Agent>) {
        self.0.insert(agent.id.0.clone(), Arc::downgrade(agent));
    }

    /// Is `caller` gone: an id that names no agent of this kernel, or the agent marked
    /// here? The operator (`kernel`) and a peer's agent (`<guid>|<agent>`, not a record
    /// of this kernel) are never gone.
    pub(crate) fn has(&mut self, kernel: &Kernel, caller: &str) -> bool {
        self.0.retain(|id, was| {
            kernel
                .resolve_target(id)
                .is_some_and(|a| std::ptr::eq(was.as_ptr(), Arc::as_ptr(&a)))
        });
        if caller == "kernel" || caller.contains('|') {
            return false;
        }
        kernel.resolve_target(caller).is_none() || self.0.contains_key(caller)
    }
}

/// Every bridge's watches, for the kernel the bundle is registered in.
#[derive(Default)]
pub(crate) struct Watches {
    /// One lock per bridge: a change of its watch waits for the disk, and no other
    /// bridge's does with it.
    by_bridge: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Held>>>>,
}

/// Who holds a watch: the sending agent, or the operator.
fn caller() -> String {
    fantastic_kernel::send::current_origin().map_or_else(|| "kernel".to_string(), |a| a.0)
}

fn parent_of(norm: &str) -> String {
    match norm.rsplit_once('/') {
        Some((p, _)) if !p.is_empty() => p.to_string(),
        _ => ".".to_string(),
    }
}

fn under(root: &Path, norm: &str) -> PathBuf {
    if norm == "." {
        root.to_path_buf()
    } else {
        root.join(norm)
    }
}

/// The deepest folder above `target` that is there now, as the system names it, and the rest of
/// the path below it (the part a later `added` event will name).
fn nearest_existing(target: &Path) -> Option<(PathBuf, PathBuf)> {
    target.ancestors().skip(1).find_map(|above| {
        let dir = above.canonicalize().ok().filter(|c| c.is_dir())?;
        Some((dir, target.strip_prefix(above).ok()?.to_path_buf()))
    })
}

fn paths_json(held: &Paths) -> Value {
    json!(held.keys().collect::<Vec<_>>())
}

/// What the held paths look like on disk right now.
#[derive(Default)]
struct Layout {
    /// canonical file path → the watched path it reports as
    files: HashMap<PathBuf, String>,
    /// canonical directory → the watched path it reports as (its entries map
    /// to `<path>/<name>`)
    dirs: HashMap<PathBuf, String>,
    /// the held paths whose target does not exist
    missing: BTreeSet<String>,
    /// the directories that must be watched (non-recursively) for every change
    /// to a held path to be an event
    watch: BTreeSet<PathBuf>,
}

fn layout(root: &Path, norms: &BTreeSet<String>) -> Layout {
    let mut l = Layout::default();
    for norm in norms {
        l.place(&under(root, norm), norm);
    }
    l
}

impl Layout {
    /// Put the held path `norm` where it belongs. What it is comes from one look: its folder may
    /// be replaced at any moment, and two looks that disagree would leave it out of the layout,
    /// so that no change of it is an event any more.
    fn place(&mut self, target: &Path, norm: &str) {
        let is = std::fs::metadata(target).ok();
        let file = is.as_ref().is_some_and(std::fs::Metadata::is_file);
        if let Some(m) = is {
            if m.is_dir() {
                if let Ok(c) = target.canonicalize() {
                    self.watch.insert(c.clone());
                    self.dirs.insert(c, norm.to_string());
                    return;
                }
            } else if !file {
                return;
            }
        }
        // a file in its folder; or a path that is not there, or went with its folder meanwhile
        let Some((dir, rest)) = nearest_existing(target) else {
            return;
        };
        if !file || rest.components().count() > 1 {
            self.missing.insert(norm.to_string());
        }
        self.watch.insert(dir.clone());
        self.files.insert(dir.join(rest), norm.to_string());
    }
}

/// A watched folder that was deleted or moved away takes its watch with it, on every OS
/// that watches the folder itself and not its path (FSEvents watches the path): each such
/// folder of `batch` leaves `armed`, so [`settle`] arms the one now at that path. Returns
/// the watched paths they report as, and the watched files directly in them.
fn disarm(
    batch: &HashSet<notify::Event>,
    lay: &Layout,
    armed: &mut BTreeSet<PathBuf>,
) -> Vec<String> {
    if cfg!(target_os = "macos") {
        return Vec::new();
    }
    batch
        .iter()
        .filter(|ev| {
            matches!(
                ev.kind,
                EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
            )
        })
        .flat_map(|ev| &ev.paths)
        .filter(|p| armed.remove(*p))
        .flat_map(|p| {
            let files = lay.files.iter().filter(move |(f, _)| f.parent() == Some(p));
            lay.dirs
                .get(p)
                .into_iter()
                .chain(files.map(|(_, norm)| norm))
        })
        .cloned()
        .collect()
}

/// Watch every directory the held paths need, then describe the disk again.
/// Repeats until the description needs nothing new, so the returned layout was
/// computed after every directory it names was armed: a change after that point
/// is an event, and a change before it is in the layout. A directory that cannot
/// be armed while it still exists is an error (the first one, as text); a
/// directory that vanished meanwhile is not.
fn settle(
    root: &Path,
    norms: &BTreeSet<String>,
    watcher: &Weak<Mutex<RecommendedWatcher>>,
    armed: &mut BTreeSet<PathBuf>,
) -> Result<Layout, String> {
    loop {
        let lay = layout(root, norms);
        let fresh: Vec<PathBuf> = lay
            .watch
            .iter()
            .filter(|d| !armed.contains(*d))
            .cloned()
            .collect();
        if fresh.is_empty() {
            return Ok(lay);
        }
        if let Some(w) = watcher.upgrade() {
            if let Ok(mut w) = w.lock() {
                for d in fresh {
                    match w.watch(&d, RecursiveMode::NonRecursive) {
                        Ok(()) => {
                            armed.insert(d);
                        }
                        Err(e) if d.exists() => {
                            return Err(format!("{}: {e}", d.display()));
                        }
                        // gone meanwhile: not armed, the next layout is without it
                        Err(_) => {}
                    }
                }
                continue;
            }
        }
        // the watcher was dropped: nothing is armed any more, and the task ends
        return Ok(lay);
    }
}

/// The stamp of every held path that exists now, as the seed of the judgement:
/// a held file, and every current entry of a held directory (one level, the watch
/// is not recursive). Taken right after the arm, so a later event is judged
/// against what the disk held when the watch went live. A path that was missing
/// in the layout the arm was computed from is left out even if it exists by now:
/// it appeared after the arm, and the first judgement reports it as `added`.
fn seed(
    root: &Path,
    norms: &BTreeSet<String>,
    missing: &BTreeSet<String>,
) -> HashMap<String, Stamp> {
    entries(root, norms.difference(missing))
        .filter_map(|rel| stamp_of(&under(root, &rel)).map(|s| (rel, s)))
        .collect()
}

/// The held paths `norms`, and every entry there is now of those that are folders.
fn entries<'a>(
    root: &'a Path,
    norms: impl Iterator<Item = &'a String> + 'a,
) -> impl Iterator<Item = String> + 'a {
    norms.flat_map(|norm| {
        let inside = std::fs::read_dir(under(root, norm)).into_iter().flatten();
        let inside = inside.flatten().map(move |e| {
            let name = e.file_name().to_string_lossy().to_string();
            if norm == "." {
                name
            } else {
                format!("{norm}/{name}")
            }
        });
        std::iter::once(norm.clone()).chain(inside)
    })
}

impl Watches {
    fn of(&self, bridge: &str) -> Arc<tokio::sync::Mutex<Held>> {
        let mut all = self.by_bridge.lock().expect("watches");
        Arc::clone(all.entry(bridge.to_string()).or_default())
    }

    /// `watch_path {path}`, exposed.
    pub(crate) async fn watch_path(&self, at: At, path: String) -> Value {
        let me = caller();
        let (at, root) = fantastic_fs::off(move || {
            let root = gate(&at, &path).map(|root| (root, path));
            (at, root)
        })
        .await;
        let (root, path) = match root {
            Ok(r) => r,
            Err(refused) => return refused,
        };
        let norm = crate::norm(&path)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| ".".into());
        let mut held = self.of(&at.id.0).lock_owned().await;
        // a call made before its caller was deleted takes no hold: nothing would release it
        if held.gone.has(&at.kernel, &me) {
            return rf::unknown_agent(&me);
        }
        let mut paths = held.paths.clone();
        paths.entry(norm.clone()).or_default().insert(me);
        // A missing path is accepted and pending: its nearest existing ancestor
        // is armed until the path appears.
        let armed = match arm(&at, root, &paths).await {
            Ok(armed) => armed,
            // a watch that did not arm is not a watch: the holds stay as they were
            Err(e) => {
                return rf::refusal_hint(
                    rf::TRANSPORT_ERROR,
                    crate::REFUSALS
                        .render("watch_unarmed", &[("path", &quote_str(&norm)), ("e", &e)]),
                    crate::REFUSALS.text("watch_unarmed_hint"),
                );
            }
        };
        let mut out = json!({"watching": norm, "paths": paths_json(&paths)});
        if armed.as_ref().is_some_and(|a| a.pending(&norm)) {
            out["pending"] = json!(true);
        }
        held.put(&at, paths, armed);
        out
    }

    /// `unwatch_path {path}`: drop the caller's hold.
    pub(crate) async fn unwatch_path(&self, at: At, path: String) -> Value {
        let me = caller();
        let (at, root) = fantastic_fs::off(move || {
            let root = at.root();
            (at, root)
        })
        .await;
        let root = match crate::clamped(&root) {
            Ok(r) => r.to_path_buf(),
            Err(e) => return e,
        };
        // a path no hold can be on (absolute, or leading out) is the
        // caller's argument: refused, never read as the root's hold
        let Some(norm) = crate::norm(&path) else {
            return fantastic_fs::off(move || {
                crate::path_refusal("unwatch_path", "path", &root, &path)
            })
            .await;
        };
        let norm = if norm.is_empty() { ".".into() } else { norm };
        let mut held = self.of(&at.id.0).lock_owned().await;
        let mut paths = held.paths.clone();
        if let Some(holders) = paths.get_mut(&norm) {
            holders.remove(&me);
            if holders.is_empty() {
                paths.remove(&norm);
            }
        }
        held.keep(&at, Some(root), paths).await;
        json!({"watching": false, "paths": paths_json(&held.paths)})
    }

    /// `holder` is being deleted: drop every hold it has on the bridge `at`, whatever its
    /// paths, and mark it gone, so a `watch_path` of its that reaches the bridge after
    /// this takes no hold.
    pub(crate) async fn release_holder(&self, at: At, holder: &Arc<Agent>) {
        let mut held = self.of(&at.id.0).lock_owned().await;
        held.gone.mark(holder);
        let mut paths = held.paths.clone();
        paths.retain(|_, holders| {
            holders.remove(&holder.id.0);
            !holders.is_empty()
        });
        let (at, root) = fantastic_fs::off(move || {
            let root = at.root().ok();
            (at, root)
        })
        .await;
        held.keep(&at, root, paths).await;
    }

    /// The bridge is going away: its watcher (and so its task) goes with it.
    pub(crate) fn drop_bridge(&self, agent_id: &AgentId) {
        let gone = self.by_bridge.lock().expect("watches").remove(&agent_id.0);
        // closing a disk watch may keep its thread
        drop(tokio::task::spawn_blocking(move || drop(gone)));
    }
}

/// The folder a `watch_path` of `path` watches in, or its refusal. A folder on the way to
/// an exposed path is watched as it is listed.
fn gate(at: &At, path: &str) -> Result<PathBuf, Value> {
    let (root, allow) = (at.root(), crate::allow_list(&at.meta));
    if !crate::leads_to(&allow, path) {
        if let Some(refused) = crate::gate_path("watch_path", "path", &root, &allow, path) {
            return Err(refused);
        }
    }
    crate::clamped(&root).map(Path::to_path_buf)
}

impl Held {
    /// Hold `paths` from now on, watched by `armed`: with no pause in between, so a call cut
    /// on its way leaves the watch as it was. The old watcher goes once the new one stands.
    fn put(&mut self, at: &At, paths: Paths, armed: Option<Armed>) {
        let old = std::mem::replace(&mut self.watcher, armed.as_ref().map(Armed::watcher));
        // closing a disk watch may keep its thread
        drop(tokio::task::spawn_blocking(move || drop(old)));
        self.hold(paths);
        match armed {
            Some(armed) => armed.follow(at, Arc::clone(&self.now), Arc::clone(&self.told)),
            // nobody follows the bridge any more: who comes next is told from then on
            None => self.told = Arc::default(),
        }
    }

    fn hold(&mut self, paths: Paths) {
        self.now.lock().expect("held paths").clone_from(&paths);
        self.paths = paths;
    }

    /// Hold `paths`, some of what was held. What is left was armed before, so a re-arm that
    /// fails now (the system has no watch left to give), or a `root` that is no folder it may
    /// serve, leaves the watch that stands: whoever still holds a path goes on hearing it.
    async fn keep(&mut self, at: &At, root: Option<PathBuf>, paths: Paths) {
        if paths == self.paths {
            return;
        }
        if paths.is_empty() {
            return self.put(at, paths, None);
        }
        let armed = match root {
            Some(root) => arm(at, root, &paths).await.ok().flatten(),
            None => None,
        };
        match armed {
            Some(armed) => self.put(at, paths, Some(armed)),
            None => self.hold(paths),
        }
    }
}

/// A disk watch that stands and is not followed yet.
struct Armed {
    watcher: Arc<Mutex<RecommendedWatcher>>,
    watching: Watching,
    /// The watcher alone keeps the channel open: dropped, it ends the task.
    record: tokio::sync::mpsc::WeakUnboundedSender<Heard>,
    rx: tokio::sync::mpsc::UnboundedReceiver<Heard>,
    waiting: Arc<Waiting>,
}

/// Arm the ONE disk watcher a bridge runs, over `paths` in `root`; none for no path. Says
/// why when it could not be armed.
async fn arm(at: &At, root: PathBuf, paths: &Paths) -> Result<Option<Armed>, String> {
    if paths.is_empty() {
        return Ok(None);
    }
    let norms: BTreeSet<String> = paths.keys().cloned().collect();
    let (kernel, me) = (Arc::clone(&at.kernel), at.id.clone());
    let armed = fantastic_fs::off(move || Armed::at(kernel, me, root, norms)).await?;
    Ok(Some(armed))
}

impl Armed {
    fn at(
        kernel: Arc<Kernel>,
        me: AgentId,
        root: PathBuf,
        norms: BTreeSet<String>,
    ) -> Result<Self, String> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Heard>();
        let record = tx.downgrade();
        let waiting = Arc::new(Waiting::default());
        let offered = Arc::clone(&waiting);
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                offer(&offered, &tx, ev);
            }
        })
        .map_err(|e| crate::REFUSALS.render("watcher_no_start", &[("e", &e.to_string())]))?;
        let watcher = Arc::new(Mutex::new(watcher));
        let weak = Arc::downgrade(&watcher);
        let mut armed = BTreeSet::new();
        let lay = settle(&root, &norms, &weak, &mut armed)?;
        // the stamps the judgement starts from: what the disk holds at the arm
        let stamps = seed(&root, &norms, &lay.missing);
        // what this watch shows: the folder it was armed in, and the bridge's `allow`
        let shown = (Some(root.clone()), shows(&kernel, &me).1);
        Ok(Self {
            watcher,
            watching: Watching {
                kernel,
                me,
                norms,
                weak,
                armed,
                lay,
                root: Some(root),
                fresh: Some((shown, stamps)),
                again: false,
            },
            record,
            rx,
            waiting,
        })
    }

    fn watcher(&self) -> Arc<Mutex<RecommendedWatcher>> {
        Arc::clone(&self.watcher)
    }

    /// Was the held path `norm` missing when the watch was armed?
    fn pending(&self, norm: &str) -> bool {
        self.watching.lay.missing.contains(norm)
    }

    /// The task that hears this watch, for who holds its paths `now`: a hold that is let go
    /// meanwhile is told nothing more. What changed is judged against `told`.
    fn follow(self, at: &At, now: Arc<Mutex<Paths>>, told: Arc<Mutex<Told>>) {
        let Self {
            mut watching,
            record,
            mut rx,
            waiting,
            ..
        } = self;
        let (k, me) = (Arc::clone(&at.kernel), at.id.clone());
        let bridge = me.0.clone();
        let tap = Tap {
            kernel: Arc::downgrade(&k),
            token: k.add_lifecycle_subscriber(Arc::new(move |ev: &Value, _body| {
                if moves(ev, &bridge) {
                    if let Some(tx) = record.upgrade() {
                        let _ = tx.send(Heard::Record);
                    }
                }
            })),
        };
        at.kernel.spawn_task(&at.id, "watch_path", async move {
            let _tap = tap;
            // the first pass has no events: it judges the pending paths as armed, and the
            // record, which may have been written between its read for the arm and the tap
            let mut first_pass = true;
            loop {
                let mut batch: HashSet<notify::Event> = HashSet::new();
                let (mut written, mut closed) = (true, false);
                if !first_pass {
                    (written, closed) = hear(&mut rx, &waiting, &mut batch).await;
                    if closed && batch.is_empty() && !written {
                        return;
                    }
                }
                first_pass = false;
                let (now_, told_) = (Arc::clone(&now), Arc::clone(&told));
                let (back, moved, changes) = fantastic_fs::off(move || {
                    let mut told = told_.lock().expect("told paths");
                    watching.join(&mut told, &now_.lock().expect("held paths").clone());
                    // another watch of this bridge may have gone to the new folder already
                    let left = told.shown.as_ref().is_none_or(|s| s.0 != watching.root);
                    let moved = if written || left {
                        watching.moved(&mut told, &mut batch)
                    } else {
                        Vec::new()
                    };
                    let changes = watching.judged(&mut told.stamps, &batch);
                    drop(told);
                    (watching, moved, changes)
                })
                .await;
                watching = back;
                for (rel, kind) in moved {
                    tell(&k, &me, &held_now(&now), &rel, kind).await;
                }
                // `allow` is read LIVE: a path the bridge stopped showing after the
                // watch was armed reports nothing more.
                let allow = k
                    .resolve_target(me.as_str())
                    .map(|a| crate::allow_list(&a.record().meta))
                    .unwrap_or_default();
                for (rel, kind) in changes {
                    if crate::listed(&allow, &rel) {
                        tell(&k, &me, &held_now(&now), &rel, kind).await;
                    }
                }
                if closed {
                    return;
                }
            }
        });
    }
}

/// A path that changed, and how.
type Change = (String, &'static str);

/// What a watch knows of the disk: read and judged off the agents' threads.
struct Watching {
    kernel: Arc<Kernel>,
    me: AgentId,
    /// The held paths.
    norms: BTreeSet<String>,
    weak: Weak<Mutex<RecommendedWatcher>>,
    /// The folders watched.
    armed: BTreeSet<PathBuf>,
    lay: Layout,
    /// The folder it is armed in.
    root: Option<PathBuf>,
    /// What the bridge showed and what was there at the arm, until it is joined to what was told.
    fresh: Option<(Shown, HashMap<String, Stamp>)>,
    /// The next judgement looks at everything there is, not at what the events name alone.
    again: bool,
}

impl Watching {
    /// THE FIRST LOOK OF A NEW WATCH: a path nobody held before is told from the arm on, one
    /// that was held goes on from what was told of it last. What is held no more is forgotten.
    fn join(&mut self, told: &mut Told, now: &Paths) {
        let Some((shown, fresh)) = self.fresh.take() else {
            return;
        };
        told.norms.retain(|n| now.contains_key(n));
        let known = |norms: &BTreeSet<String>, rel: &str| norms.iter().any(|n| covers(n, rel));
        told.stamps.retain(|rel, _| known(&told.norms, rel));
        self.again = !told.norms.is_empty();
        for (rel, stamp) in fresh {
            if !known(&told.norms, &rel) {
                told.stamps.insert(rel, stamp);
            }
        }
        let held = self.norms.iter().filter(|n| now.contains_key(*n));
        told.norms.extend(held.cloned());
        if !self.again {
            told.shown = None;
        }
        told.shown.get_or_insert(shown);
    }

    /// The bridge's record was written. When it names another folder, or shows other
    /// paths, every path is judged again there, what was shown against what is; the events
    /// of `batch` are of the old one.
    fn moved(&mut self, told: &mut Told, batch: &mut HashSet<notify::Event>) -> Vec<Change> {
        let now = shows(&self.kernel, &self.me);
        let same = told.shown.as_ref() == Some(&now);
        if same && self.root == now.0 {
            return Vec::new();
        }
        batch.clear();
        leave(&self.weak, &mut self.armed);
        self.lay = Layout::default();
        self.root.clone_from(&now.0);
        if let Some(root) = now.0.clone() {
            self.settle(&root);
        }
        self.again = same;
        if same {
            return Vec::new();
        }
        let shown = |told: &Told| {
            let allow = told.shown.as_ref().map(|s| s.1.as_slice());
            visible(&told.stamps, allow.unwrap_or_default())
        };
        let was = shown(told);
        told.stamps = now
            .0
            .as_deref()
            .map(|root| seed(root, &told.norms, &BTreeSet::new()))
            .unwrap_or_default();
        told.shown = Some(now);
        let is = shown(told);
        let paths: BTreeSet<&String> = was.keys().chain(is.keys()).collect();
        paths
            .into_iter()
            .filter_map(|rel| judge(was.get(rel), is.get(rel)).map(|kind| (rel.clone(), kind)))
            .collect()
    }

    /// Re-arm closer to any held path whose folders have appeared since; a
    /// failed re-arm keeps the layout the watch already has.
    fn settle(&mut self, root: &Path) {
        if let Ok(l) = settle(root, &self.norms, &self.weak, &mut self.armed) {
            self.lay = l;
        }
    }

    /// What changed, by the events of `batch` and the paths still pending.
    fn judged(
        &mut self,
        stamps: &mut HashMap<String, Stamp>,
        batch: &HashSet<notify::Event>,
    ) -> Vec<Change> {
        // no folder it may serve: nothing to judge until its record names one
        let Some(root) = self.root.clone() else {
            return Vec::new();
        };
        // a held folder replaced within the batch is judged itself, and so is a held
        // file in a replaced folder: no event names them
        let replaced = disarm(batch, &self.lay, &mut self.armed);
        self.settle(&root);
        // Judge, then settle again, until the settle arms nothing new. The
        // layout is read before the stamps, so a folder or file that appeared in
        // between is judged here but its folder is not armed yet: a later write
        // to it would raise no event. When the second settle arms something,
        // every path is judged once more, and the last settle is the one that
        // armed nothing: a change after it is an event, a change before it is
        // in the stamps.
        let mut changes: Vec<Change> = Vec::new();
        loop {
            // the paths to judge: the path of every event (an access is no
            // change), and every held path with no stamp (a pending one)
            let mut touched: BTreeSet<String> = replaced.iter().cloned().collect();
            for ev in batch {
                if matches!(ev.kind, EventKind::Access(_)) {
                    continue;
                }
                for p in &ev.paths {
                    if let Some(rel) = relative(p, &self.lay.files, &self.lay.dirs) {
                        touched.insert(rel);
                    }
                }
            }
            let pending = self.norms.iter().filter(|n| !stamps.contains_key(*n));
            touched.extend(pending.cloned());
            if self.again {
                touched.extend(entries(&root, self.norms.iter()));
                touched.extend(stamps.keys().cloned());
            }
            // each is judged against its LAST stamp, never the arm stamp, and the
            // stamp is kept current even when the path is not exposed
            for rel in touched {
                let now = stamp_of(&under(&root, &rel));
                if let Some(kind) = judge(stamps.get(&rel), now.as_ref()) {
                    changes.push((rel.clone(), kind));
                }
                match now {
                    Some(s) => {
                        stamps.insert(rel, s);
                    }
                    None => {
                        stamps.remove(&rel);
                    }
                }
            }
            let armed_before = self.armed.len();
            self.settle(&root);
            if self.armed.len() == armed_before {
                self.again = false;
                return changes;
            }
        }
    }
}

/// The disk events sent to a watch's task that it has not taken yet.
type Waiting = Mutex<HashSet<notify::Event>>;

/// A disk event, for the watch's task. A file written without a pause raises the same
/// event at every write, faster than the task may take them: an event equal to one
/// that still waits to be taken is not sent again, so what waits is one of each and
/// does not grow with the writes. The task judges a path after it took the path's
/// event, so the write that raised the event left out is judged with it.
fn offer(waiting: &Waiting, tx: &tokio::sync::mpsc::UnboundedSender<Heard>, ev: notify::Event) {
    let mut waiting = waiting
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !waiting.contains(&ev) {
        waiting.insert(ev.clone());
        let _ = tx.send(Heard::Disk(ev));
    }
}

/// What a watch hears next, as one batch: everything up to a pause of [`DEBOUNCE`]. A
/// disk event heard again is kept once: a file written without a pause raises the same
/// event at every write, for as long as it is written, and the batch must not grow
/// with them. Returns whether the bridge's record was written, and whether the watch
/// ended.
async fn hear(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Heard>,
    waiting: &Waiting,
    batch: &mut HashSet<notify::Event>,
) -> (bool, bool) {
    let mut written = false;
    let mut heard = rx.recv().await;
    loop {
        match heard {
            Some(Heard::Disk(e)) => {
                waiting
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&e);
                batch.insert(e);
            }
            Some(Heard::Record) => written = true,
            None => return (written, true),
        }
        match tokio::time::timeout(DEBOUNCE, rx.recv()).await {
            Ok(next) => heard = next,
            Err(_) => return (written, false),
        }
    }
}

/// The stamps of the paths the bridge shows with this `allow`.
fn visible(stamps: &HashMap<String, Stamp>, allow: &[String]) -> HashMap<String, Stamp> {
    stamps
        .iter()
        .filter(|(rel, _)| crate::listed(allow, rel))
        .map(|(rel, s)| (rel.clone(), s.clone()))
        .collect()
}

/// Every directory this watch armed is watched no more (one that is gone was let go of).
fn leave(watcher: &Weak<Mutex<RecommendedWatcher>>, armed: &mut BTreeSet<PathBuf>) {
    let left = std::mem::take(armed);
    if let Some(w) = watcher.upgrade() {
        if let Ok(mut w) = w.lock() {
            for d in left {
                let _ = w.unwatch(&d);
            }
        }
    }
}

/// Who holds which path now.
fn held_now(now: &Mutex<Paths>) -> Paths {
    now.lock().expect("held paths").clone()
}

/// Is `rel` the held path `norm`, or an entry of that folder?
fn covers(norm: &str, rel: &str) -> bool {
    rel == norm || parent_of(rel) == norm
}

/// One change of a shown path: the bridge's own `changed`, and each view's copy. Nothing when
/// nobody holds it any more.
async fn tell(
    kernel: &Arc<Kernel>,
    bridge: &AgentId,
    holders: &BTreeMap<String, BTreeSet<String>>,
    rel: &str,
    kind: &str,
) {
    if !holders.keys().any(|norm| covers(norm, rel)) {
        return;
    }
    kernel
        .emit(
            bridge,
            json!({"type": "changed", "path": rel, "kind": kind}),
        )
        .await;
    relay_to_views(kernel, bridge, holders, rel, kind);
}

/// Push one change to each VIEW caller whose watch
/// covers it, and only where its scope on this bridge admits it (its own `path`). The kernel's own watch would mirror every change to a watcher, so a view is
/// never a kernel watcher of its bridge.
pub(crate) fn relay_to_views(
    kernel: &Arc<Kernel>,
    bridge: &AgentId,
    holders: &BTreeMap<String, BTreeSet<String>>,
    rel: &str,
    kind: &str,
) {
    let ev = json!({"type": "changed", "path": rel, "kind": kind});
    for (norm, callers) in holders {
        if !covers(norm, rel) {
            continue;
        }
        for caller in callers {
            let caller = AgentId::from(caller.as_str());
            if let Some((scope_kind, own)) = views::caller_scope(kernel, &bridge.0, Some(&caller)) {
                if views::inside(&scope_kind, &own, rel) {
                    views::deliver(kernel, &caller.0, ev.clone());
                }
            }
        }
    }
}

/// An event path → the watched path it belongs to (a file, or a watched
/// directory's entry), or `None`.
fn relative(
    p: &Path,
    files: &HashMap<PathBuf, String>,
    dirs: &HashMap<PathBuf, String>,
) -> Option<String> {
    let canon = match (p.parent(), p.file_name()) {
        (Some(parent), Some(name)) => parent.canonicalize().ok()?.join(name),
        _ => return None,
    };
    if let Some(norm) = files.get(&canon) {
        return Some(norm.clone());
    }
    let d = dirs.get(canon.parent()?)?;
    let name = canon.file_name()?.to_string_lossy().to_string();
    Some(if d == "." {
        name
    } else {
        format!("{d}/{name}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(ino: u64, ctime_ns: i128, mtime_ns: i128, size: u64) -> Stamp {
        Stamp {
            ino,
            ctime_ns,
            mtime_ns,
            size,
        }
    }

    /// A held file whose folder is replaced while it is looked at is in every layout, watched in
    /// its folder or as missing: one left out would report nothing more.
    #[test]
    fn a_file_whose_folder_is_replaced_meanwhile_is_in_every_layout() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        for d in ["e", "next"] {
            std::fs::create_dir(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("x"), d).unwrap();
        }
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let (e, next, gone) = (root.join("e"), root.join("next"), root.join("gone"));
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    std::fs::rename(&e, &gone).unwrap();
                    std::fs::rename(&next, &e).unwrap();
                    std::fs::rename(&gone, &next).unwrap();
                }
            });
            let held = BTreeSet::from(["e/x".to_string()]);
            let left_out = (0..20_000)
                .filter(|_| {
                    let l = layout(&root, &held);
                    l.files.len() != 1 || l.watch.is_empty()
                })
                .count();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(left_out, 0);
        });
    }

    #[test]
    fn judge_covers_every_row_of_the_table() {
        let a = st(1, 10, 10, 4);
        assert_eq!(judge(None, Some(&a)), Some("added"));
        assert_eq!(judge(Some(&a), None), Some("deleted"));
        assert_eq!(judge(Some(&a), Some(&st(2, 10, 10, 4))), Some("added"));
        assert_eq!(judge(Some(&a), Some(&st(1, 10, 10, 5))), Some("modified"));
        assert_eq!(judge(Some(&a), Some(&st(1, 10, 11, 4))), Some("modified"));
        assert_eq!(judge(Some(&a), Some(&st(1, 11, 10, 4))), Some("modified"));
        assert_eq!(judge(Some(&a), Some(&a)), None);
        assert_eq!(judge(None, None), None);
    }

    #[test]
    fn judge_reports_delete_then_restore_with_a_preserved_stamp() {
        // the comparison is against the LAST stamp: a delete clears it, and the
        // same stamp back is a new file at the path
        let s = st(7, 100, 100, 3);
        let mut stamps: HashMap<&str, Stamp> = HashMap::new();
        stamps.insert("f", s.clone());
        assert_eq!(judge(stamps.get("f"), None), Some("deleted"));
        stamps.remove("f");
        assert_eq!(judge(stamps.get("f"), Some(&s)), Some("added"));
        stamps.insert("f", s.clone());
        assert_eq!(judge(stamps.get("f"), Some(&s)), None);
    }

    #[test]
    fn judge_chmod_only_is_modified_and_a_replay_is_dropped() {
        // same inode, mtime and size; only the change time moved (a chmod)
        let a = st(3, 100, 50, 9);
        assert_eq!(judge(Some(&a), Some(&st(3, 101, 50, 9))), Some("modified"));
        // a replayed event for an unchanged entry carries the same stamp
        assert_eq!(judge(Some(&a), Some(&a.clone())), None);
    }

    /// The event a write to `name` raises.
    fn modified(name: &str) -> notify::Event {
        notify::Event::new(EventKind::Modify(ModifyKind::Data(
            notify::event::DataChange::Any,
        )))
        .add_path(PathBuf::from("/served").join(name))
    }

    /// A file written without a pause raises one and the same event at every write.
    /// 10,000 of them offered while the task takes none: one waits. Once the task took
    /// it, the next one is sent again.
    #[tokio::test]
    async fn an_event_raised_again_waits_to_be_taken_once() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Heard>();
        let waiting = Waiting::default();
        for _ in 0..10_000 {
            offer(&waiting, &tx, modified("job.log"));
        }
        offer(&waiting, &tx, modified("other.txt"));
        assert_eq!(rx.len(), 2, "what waits to be taken");
        let mut batch = HashSet::new();
        let heard = hear(&mut rx, &waiting, &mut batch);
        let heard = tokio::time::timeout(Duration::from_secs(5), heard).await;
        assert_eq!(heard.ok(), Some((false, false)));
        assert_eq!(batch.len(), 2, "{batch:?}");
        offer(&waiting, &tx, modified("job.log"));
        assert_eq!(rx.len(), 1, "taken, it is sent again");
    }

    /// The task takes an event, and the next write raises it again before the batch
    /// ends: a batch of 10,000 of one event, and one of another file, holds two.
    #[tokio::test]
    async fn a_batch_keeps_an_event_heard_again_once() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Heard>();
        for _ in 0..10_000 {
            tx.send(Heard::Disk(modified("job.log"))).ok().unwrap();
        }
        tx.send(Heard::Disk(modified("other.txt"))).ok().unwrap();
        tx.send(Heard::Record).ok().unwrap();
        drop(tx);
        let mut batch = HashSet::new();
        let (written, closed) = hear(&mut rx, &Waiting::default(), &mut batch).await;
        assert!(written && closed);
        assert_eq!(batch.len(), 2, "{batch:?}");
    }

    #[test]
    fn stamp_of_reads_a_file_and_nothing_at_a_missing_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("f");
        assert_eq!(stamp_of(&f), None);
        std::fs::write(&f, "abc").unwrap();
        let s = stamp_of(&f).expect("a stamp for an existing file");
        assert_eq!(s.size, 3);
        assert_eq!(stamp_of(&f), Some(s));
    }
}
