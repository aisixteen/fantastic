//! A CHANGED RENDERER IS DRAWN AGAIN. The record's `renderer` is a file the agent's maker
//! writes and edits after the agent is there, whether its program runs or not. From the
//! agent's boot on the file is watched (native disk events), and when its text is another
//! one the agent writes its own `renderer` field, as it is: that is the update every page
//! holding the agent already draws it again on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fantastic_kernel::bundle::Handler;
use fantastic_kernel::{AgentId, Kernel};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Map, Value};
use tokio::sync::mpsc;

/// The watcher of an agent's renderer file. Dropped, it ends the task that follows it.
type Eye = Arc<Mutex<RecommendedWatcher>>;

/// Each agent's renderer file and its watcher.
#[derive(Default)]
struct Eyes(Mutex<HashMap<String, (PathBuf, Eye)>>);

fn eyes(kernel: &Kernel) -> Arc<Eyes> {
    kernel.extension::<Eyes>("py_agent.redraw")
}

/// The renderer file `record` names.
fn file_of(record: &Map<String, Value>) -> Option<PathBuf> {
    let folder = record.get("folder")?.as_str().filter(|f| !f.is_empty())?;
    let file = record.get("renderer")?.as_str().filter(|f| !f.is_empty())?;
    Some(Path::new(folder).join(file))
}

/// The renderer's text now: none while it is missing or still being written.
fn text_of(record: &Map<String, Value>) -> Option<String> {
    crate::PyAgentBundle
        .renderer(record)
        .filter(|t| !t.trim().is_empty())
}

/// The nearest folder of `file` that exists.
fn near(file: &Path) -> PathBuf {
    file.ancestors()
        .skip(1)
        .find(|p| p.is_dir())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// Watches the nearest folder of `file`, moving down as its folders appear; `at` is the one
/// watched now. A folder made again under its name is another folder, so it is watched anew.
fn arm(eye: &std::sync::Weak<Mutex<RecommendedWatcher>>, file: &Path, at: &mut Option<PathBuf>) {
    let Some(eye) = eye.upgrade() else { return };
    let mut eye = eye.lock().expect("py_agent redraw");
    loop {
        if let Some(old) = at.take() {
            let _ = eye.unwatch(&old);
        }
        let dir = near(file);
        if eye.watch(&dir, RecursiveMode::NonRecursive).is_err() {
            return;
        }
        let nearest = near(file) == dir;
        *at = Some(dir);
        if nearest {
            return;
        }
    }
}

/// Follow the renderer file of agent `id`, whose record is `record`; the same file is
/// followed once.
pub(crate) fn follow(id: &AgentId, kernel: &Arc<Kernel>, record: &Map<String, Value>) {
    let Some(file) = file_of(record) else {
        forget(id, kernel);
        return;
    };
    let eyes = eyes(kernel);
    let mut eyes = eyes.0.lock().expect("py_agent redraw");
    if eyes.get(id.as_str()).is_some_and(|(f, _)| *f == file) {
        return;
    }
    // `true` where a file or a folder came, went or was renamed
    let (tx, mut rx) = mpsc::unbounded_channel::<bool>();
    let eye = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
        let Ok(ev) = ev else { return };
        // reading the file is an event too, and no change
        if !matches!(ev.kind, EventKind::Access(_)) {
            let _ = tx.send(!matches!(
                ev.kind,
                EventKind::Modify(notify::event::ModifyKind::Data(_))
            ));
        }
    });
    let eye = match eye {
        Ok(eye) => Arc::new(Mutex::new(eye)),
        Err(e) => {
            fantastic_kernel::elog!("  [py_agent] {id}: its renderer is not watched: {e}");
            return;
        }
    };
    // read before the watch is there: a change in between is seen by the first pass
    let mut drawn = text_of(record);
    let weak = Arc::downgrade(&eye);
    let mut at = None;
    arm(&weak, &file, &mut at);
    eyes.insert(id.as_str().to_string(), (file.clone(), eye));
    let (k, me) = (Arc::clone(kernel), id.clone());
    kernel.spawn_task(id, "renderer", async move {
        let mut next = Some(false);
        while let Some(mut moved) = next {
            while let Ok(m) = rx.try_recv() {
                moved |= m;
            }
            if moved && (at.as_deref() != file.parent() || !at.as_deref().is_some_and(Path::is_dir))
            {
                arm(&weak, &file, &mut at);
            }
            let Some(record) = k.resolve_target(me.as_str()).map(|a| a.record().meta) else {
                return;
            };
            let name = record.get("renderer").cloned();
            let now = tokio::task::spawn_blocking(move || text_of(&record)).await;
            if let (Some(name), Ok(Some(now))) = (name, now) {
                if drawn.as_ref() != Some(&now) {
                    drawn = Some(now);
                    let mut patch = Map::new();
                    patch.insert("renderer".to_string(), name);
                    k.write_own(&me, patch, |_| async {}).await;
                }
            }
            next = rx.recv().await;
        }
    });
}

/// Agent `id` is gone, or names no renderer: its file is followed no more.
pub(crate) fn forget(id: &AgentId, kernel: &Kernel) {
    eyes(kernel)
        .0
        .lock()
        .expect("py_agent redraw")
        .remove(id.as_str());
}
