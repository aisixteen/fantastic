//! THE RENDERER, READ THROUGH THE FILE AGENT AND DRAWN AGAIN WHEN IT CHANGES. The record's
//! `renderer` is a file in `folder`, which the agent's maker writes and edits after the
//! agent is there, whether its program runs or not. py_agent reads no file itself (#935):
//! from the agent's boot on, a task of the agent reads the file through the file agent the
//! record names (`read_stream`), keeps its text for [`Handler::renderer`] (which is given a
//! record and nothing else), and follows it there (`watch_path`). When its text is another
//! one, or a page asked before the first read ended, the agent writes its own `renderer`
//! field, as it is: that is the update every page holding the agent already draws it
//! again on.
//!
//! [`Handler::renderer`]: fantastic_kernel::bundle::Handler::renderer

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel, SubscriberToken};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use crate::{ask, record_of, text_of};

/// The renderer file a record names: the file agent and the path under its root.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Target {
    files: String,
    path: String,
}

impl Target {
    /// The renderer `record` names; none when a field is absent or the name leaves the
    /// folder (absolute, or with `..`).
    pub(crate) fn of(record: &Map<String, Value>) -> Option<Self> {
        let folder = text_of(record, "folder")?;
        let files = text_of(record, "file_bridge_id")?;
        let name = text_of(record, "renderer")?;
        let mut path = folder.trim_end_matches('/').to_string();
        for part in Path::new(name).components() {
            match part {
                Component::CurDir => {}
                Component::Normal(p) => {
                    path.push('/');
                    path.push_str(p.to_str()?);
                }
                _ => return None,
            }
        }
        Some(Self {
            files: files.to_string(),
            path,
        })
    }

    /// The name its text is kept under.
    pub(crate) fn key(&self) -> String {
        format!("{}\n{}", self.files, self.path)
    }
}

/// The renderer texts read so far, and the ones asked for before they were read.
#[derive(Default)]
pub(crate) struct Renderers {
    texts: Mutex<HashMap<String, String>>,
    missed: Mutex<HashSet<String>>,
}

impl Renderers {
    /// The text kept under `key`; a miss is remembered, so the read that ends later is
    /// announced.
    pub(crate) fn get(&self, key: &str) -> Option<String> {
        let text = self.texts.lock().expect("renderers").get(key).cloned();
        if text.is_none() {
            self.missed
                .lock()
                .expect("renderers")
                .insert(key.to_string());
        }
        text
    }

    /// Keep `text` under `key` (none: forget it). Returns whether it was asked for and
    /// missed since the last time.
    fn set(&self, key: &str, text: Option<&String>) -> bool {
        let mut texts = self.texts.lock().expect("renderers");
        match text {
            Some(t) => texts.insert(key.to_string(), t.clone()),
            None => texts.remove(key),
        };
        self.missed.lock().expect("renderers").remove(key)
    }
}

/// Each followed agent: its tap of the tree's changes, and the wake of its task (the id of the
/// agent that was made or changed). Dropped (both), the task ends.
#[derive(Default)]
struct Eyes(Mutex<HashMap<String, (SubscriberToken, mpsc::UnboundedSender<String>)>>);

fn eyes(kernel: &Kernel) -> Arc<Eyes> {
    kernel.extension::<Eyes>("py_agent.redraw")
}

/// Follow the renderer of agent `id`: once per agent; its task reads the record again at
/// each change of it, and tries again what waited for one of the two agents it goes through
/// when that one is made or changed ([`crate::try_again`]).
pub(crate) fn follow(id: &AgentId, kernel: &Arc<Kernel>, cache: &Arc<Renderers>) {
    let eyes = eyes(kernel);
    let mut eyes = eyes.0.lock().expect("py_agent redraw");
    if eyes.contains_key(id.as_str()) {
        return;
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let wake = tx.clone();
    let token = kernel.add_lifecycle_subscriber(Arc::new(move |ev: &Value, _| {
        if ev["kind"] == "added" || ev["kind"] == "updated" {
            let _ = wake.send(ev["agent_id"].as_str().unwrap_or_default().to_string());
        }
    }));
    eyes.insert(id.as_str().to_string(), (token, tx));
    kernel.spawn_task(
        id,
        "renderer",
        run(Arc::clone(kernel), id.clone(), Arc::clone(cache), rx),
    );
}

/// Agent `id` is gone: its renderer is followed no more.
pub(crate) fn forget(id: &AgentId, kernel: &Kernel) {
    let gone = eyes(kernel)
        .0
        .lock()
        .expect("py_agent redraw")
        .remove(id.as_str());
    if let Some((token, _)) = gone {
        kernel.remove_state_subscriber(token);
    }
}

/// The whole file through the file agent's `read_stream`; none when it is refused
/// (missing, outside what the file agent serves), no text, or blank (still being written).
async fn load(kernel: &Arc<Kernel>, t: &Target) -> Option<String> {
    let (mut bytes, mut offset) = (Vec::new(), 0u64);
    loop {
        let out = ask(
            kernel,
            &t.files,
            json!({"type": "read_stream", "path": t.path, "offset": offset}),
        )
        .await;
        if fantastic_kernel::is_refused(&out.result) {
            return None;
        }
        if let Some(b) = out.body.as_ref().and_then(|b| b.at("bytes")) {
            bytes.extend_from_slice(b);
        }
        if out.result.get("eof").and_then(Value::as_bool) == Some(true) {
            break;
        }
        offset = out.result.get("next_offset").and_then(Value::as_u64)?;
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|t| !t.trim().is_empty())
}

/// The next change that is this agent's: of itself, or of one of the two agents it goes
/// through (made, or changed). A start that was refused is tried again on it. `None`: the agent
/// is forgotten.
async fn next_wake(
    kernel: &Arc<Kernel>,
    me: &AgentId,
    cache: &Arc<Renderers>,
    wakes: &mut mpsc::UnboundedReceiver<String>,
) -> Option<()> {
    loop {
        let who = wakes.recv().await?;
        let record = record_of(kernel, me);
        let through = |field: &str| text_of(&record, field) == Some(who.as_str());
        if who == me.as_str() || through("exec_bridge_id") || through("file_bridge_id") {
            crate::try_again(me, kernel, cache);
            return Some(());
        }
    }
}

/// The view of an agent whose renderer cannot be read: it says why, first that one of the two
/// agents it goes through is not there.
fn saying(kernel: &Kernel, me: &AgentId, refused: &Value) -> String {
    let waits = crate::helpers_there(kernel, me, &record_of(kernel, me)).err();
    let why = waits.as_ref().unwrap_or(refused);
    let why = fantastic_kernel::error_text(why).unwrap_or_else(|| why.to_string());
    let text = json!(crate::TEXTS.render("no_view", &[("why", &why)])).to_string();
    include_str!("res/no_view.js").replace("\"{text}\"", &text)
}

/// The agent's renderer task: one renderer file at a time, until the agent is forgotten.
async fn run(
    kernel: Arc<Kernel>,
    me: AgentId,
    cache: Arc<Renderers>,
    mut wakes: mpsc::UnboundedReceiver<String>,
) {
    let proxy = AgentId::from(format!("_py_r_{}", kernel.mint_id()).as_str());
    // the file followed last and the text drawn from it: followed again, it is told only when
    // its text is another one
    let mut before = None::<(String, Option<String>)>;
    loop {
        let Some(t) = Target::of(&record_of(&kernel, &me)) else {
            // no renderer named: until the record changes
            if next_wake(&kernel, &me, &cache, &mut wakes).await.is_none() {
                return;
            }
            continue;
        };
        let files = AgentId::from(t.files.as_str());
        // THE READER REGISTERS FIRST, then the watch, then the first read: a change in
        // between is seen
        let mut rx = kernel.ensure_inbox(&proxy);
        let watched = match kernel.watch(&files, proxy.clone()).await {
            Some(denied) => Err(denied),
            None => {
                let w = ask(
                    &kernel,
                    &t.files,
                    json!({"type": "watch_path", "path": t.path}),
                )
                .await;
                if fantastic_kernel::is_refused(&w.result) {
                    Err(w.result)
                } else {
                    Ok(())
                }
            }
        };
        if let Err(why) = &watched {
            fantastic_kernel::elog!("  [py_agent] {me}: its renderer is not watched: {why}");
        }
        let name = Path::new(&t.path).file_name().map(|n| n.to_os_string());
        let key = t.key();
        let (mut drawn, mut first) = match before.take().filter(|(k, _)| *k == key) {
            Some((_, text)) => (text, false),
            None => (None, true),
        };
        let ended = 'file: loop {
            let mut now = load(&kernel, &t).await;
            if let (None, Err(why)) = (&now, &watched) {
                now = Some(saying(&kernel, &me, why));
            }
            let missed = cache.set(&key, now.as_ref());
            let tell = now.is_some() && if first { missed } else { now != drawn };
            if first || now.is_some() {
                drawn = now;
            }
            first = false;
            if tell {
                if let Some(field) = record_of(&kernel, &me).get("renderer").cloned() {
                    let mut patch = Map::new();
                    patch.insert("renderer".to_string(), field);
                    kernel.write_own(&me, patch, |_| async {}).await;
                }
            }
            loop {
                tokio::select! {
                    wake = next_wake(&kernel, &me, &cache, &mut wakes) => {
                        if wake.is_none() {
                            break 'file true;
                        }
                        // another renderer, or one that could not be followed: read and
                        // followed again
                        let other = Target::of(&record_of(&kernel, &me)).as_ref() != Some(&t);
                        if other || watched.is_err() {
                            before = Some((key.clone(), drawn));
                            break 'file false;
                        }
                    }
                    item = rx.recv() => {
                        let Some(item) = item else { break 'file true };
                        let of = item.payload.get("path").and_then(Value::as_str);
                        if item.payload.get("type").and_then(Value::as_str) == Some("changed")
                            && of.and_then(|p| Path::new(p).file_name()) == name.as_deref()
                        {
                            break;
                        }
                    }
                }
            }
        };
        if watched.is_ok() {
            let _ = kernel
                .call(
                    fantastic_kernel::Item::new(
                        files.clone(),
                        json!({"type": "unwatch_path", "path": t.path}),
                    ),
                    |_| async {},
                )
                .await;
        }
        kernel.unwatch(&files, &proxy).await;
        kernel.remove_inbox(&proxy);
        if ended {
            return;
        }
    }
}
