//! THE USAGE FILE of a provider agent (#308, #1321): `usage.json` in the agent's own
//! directory, holding its running totals, so a restart keeps them. Every provider backend
//! keeps its counts through this one place.
//!
//! THE FORM is one JSON object: the counts of the total (`requests`, `input`,
//! `cache_write`, `cache_read`, `output`, and for a backend that has them the 1-hour and
//! long-context counts), `by_model` (each model's counts) and `by_agent` (each calling
//! chat's counts, with its own `by_model`). A count a backend does not have is left out;
//! a cache count left out was never reported, which is not 0.
//!
//! THE WRITES never hold a pass: a change marks the file due ([`Sidecar::changed`]) and
//! ONE writer per agent writes the newest total, again while changes keep coming, so the
//! file is never one write per request under load, and two requests that end together
//! both land in the write that follows them. Each write is a temp file and a rename: a
//! crash leaves the old file or the new one, never half of one. A graceful stop writes
//! what is due ([`Sidecar::flush`]); a hard kill loses only the changes whose write had
//! not finished.
//!
//! A FILE THAT CANNOT BE READ is an error ([`Sidecar::error`]) and is never written
//! over: it may hold real totals.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel};
use serde_json::Value;

/// The file's name, in the agent's own directory.
pub const FILE: &str = "usage.json";

/// What is due of one agent's file.
#[derive(Default)]
struct Due {
    /// A change no write has taken yet.
    dirty: bool,
    /// A writer is running: it takes the next change too.
    writing: bool,
}

/// One agent's usage file.
pub struct Sidecar {
    path: PathBuf,
    due: Mutex<Due>,
    /// One write at a time: the temp file is shared.
    io: Mutex<()>,
    /// Why the last write failed; none once a write succeeds.
    write_error: Mutex<Option<String>>,
    /// Why the file could not be read: from then on it is never written.
    read_error: Mutex<Option<String>>,
    /// Told whenever the writer goes idle.
    quiet: tokio::sync::Notify,
}

/// Every agent's file on ONE kernel ([`Kernel::extension`]), keyed by agent id.
#[derive(Default)]
struct Files(Mutex<HashMap<String, Arc<Sidecar>>>);

fn files(kernel: &Kernel) -> Arc<Files> {
    kernel.extension::<Files>("provider.usage_file")
}

/// Where the agent's file is: in its own directory. None for an in-memory kernel, whose
/// agents have no directory.
fn path_of(agent_id: &AgentId, kernel: &Kernel) -> Option<PathBuf> {
    let agent = kernel.resolve_target(agent_id.as_str())?;
    let root = &agent.root_path;
    if root.as_os_str().is_empty() {
        return None;
    }
    let dir = if root.is_absolute() {
        root.clone()
    } else {
        std::env::current_dir().ok()?.join(root)
    };
    Some(dir.join(FILE))
}

impl Sidecar {
    /// The agent's file, one per agent of a kernel. None: the agent has no directory.
    #[must_use]
    pub fn of(agent_id: &AgentId, kernel: &Kernel) -> Option<Arc<Sidecar>> {
        let all = files(kernel);
        let mut map = all.0.lock().expect("usage files poisoned");
        if let Some(f) = map.get(agent_id.as_str()) {
            return Some(Arc::clone(f));
        }
        let f = Sidecar::at(path_of(agent_id, kernel)?);
        map.insert(agent_id.as_str().to_string(), Arc::clone(&f));
        Some(f)
    }

    /// A file at `path`, apart from any agent's own.
    #[must_use]
    pub fn at(path: PathBuf) -> Arc<Sidecar> {
        Arc::new(Sidecar {
            path,
            due: Mutex::default(),
            io: Mutex::default(),
            write_error: Mutex::default(),
            read_error: Mutex::default(),
            quiet: tokio::sync::Notify::new(),
        })
    }

    /// The agent is deleted: its file goes with it, and an id created again starts clean.
    pub fn forget(agent_id: &AgentId, kernel: &Kernel) {
        let known = files(kernel)
            .0
            .lock()
            .expect("usage files poisoned")
            .remove(agent_id.as_str());
        let path = known
            .map(|f| f.path.clone())
            .or_else(|| path_of(agent_id, kernel));
        if let Some(path) = path {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Where the file is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the file holds. `None`: there is no file yet, or it cannot be read; the
    /// second is kept as the error and stops every later write.
    #[must_use]
    pub fn read(&self) -> Option<Value> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => return self.unreadable(&e.to_string()),
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.is_object() => Some(v),
            Ok(_) => self.unreadable(crate::REFUSALS.text("grammar.file_not_object")),
            Err(e) => self.unreadable(&e.to_string()),
        }
    }

    fn unreadable(&self, why: &str) -> Option<Value> {
        *self.read_error.lock().expect("usage file poisoned") =
            Some(format!("{}: {why}", self.path.display()));
        None
    }

    /// Why the file's counts are not what the agent has: it could not be read, or its
    /// last write failed.
    #[must_use]
    pub fn error(&self) -> Option<String> {
        let read = self.read_error.lock().expect("usage file poisoned").clone();
        read.or_else(|| {
            self.write_error
                .lock()
                .expect("usage file poisoned")
                .clone()
        })
    }

    /// Whether the file may be written: it was read, or there was none.
    fn writable(&self) -> bool {
        self.read_error
            .lock()
            .expect("usage file poisoned")
            .is_none()
    }

    /// The counts changed: the file is due. `total` makes the total to write, and is asked
    /// at each write, so a write always holds the newest counts. One writer runs per
    /// agent; outside a runtime the write is made here.
    pub fn changed<F>(self: &Arc<Self>, total: F)
    where
        F: Fn() -> Value + Send + Sync + 'static,
    {
        if !self.writable() {
            return;
        }
        {
            let mut due = self.due.lock().expect("usage file poisoned");
            due.dirty = true;
            if due.writing {
                return;
            }
            due.writing = true;
        }
        let me = Arc::clone(self);
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => {
                rt.spawn(async move {
                    while me.take_due() {
                        let (file, value) = (Arc::clone(&me), total());
                        let _ = tokio::task::spawn_blocking(move || file.write(&value)).await;
                    }
                });
            }
            Err(_) => {
                while me.take_due() {
                    me.write(&total());
                }
            }
        }
    }

    /// The writer takes what is due; `false` ends it: nothing is, and it is idle.
    fn take_due(&self) -> bool {
        let mut due = self.due.lock().expect("usage file poisoned");
        if due.dirty {
            due.dirty = false;
            return true;
        }
        due.writing = false;
        drop(due);
        self.quiet.notify_waiters();
        false
    }

    /// Write `total` now (a reset, a graceful stop), whatever the writer still owes.
    pub fn flush(&self, total: &Value) {
        if self.writable() {
            self.write(total);
        }
    }

    /// Until the writer is idle: every change so far is in the file, or its error is kept.
    pub async fn written(&self) {
        loop {
            let quiet = self.quiet.notified();
            tokio::pin!(quiet);
            quiet.as_mut().enable();
            {
                let due = self.due.lock().expect("usage file poisoned");
                if !due.dirty && !due.writing {
                    return;
                }
            }
            quiet.await;
        }
    }

    /// Rewrite the file with `total`: a temp file, then a rename.
    fn write(&self, total: &Value) {
        let _one = self.io.lock().expect("usage file poisoned");
        let tmp = self.path.with_extension("json.tmp");
        let written = std::fs::write(&tmp, total.to_string())
            .and_then(|()| std::fs::rename(&tmp, &self.path))
            .map_err(|e| format!("{}: {e}", self.path.display()));
        *self.write_error.lock().expect("usage file poisoned") = written.err();
    }
}
