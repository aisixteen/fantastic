//! user_store — THE USER'S HOME (`user_store.tools`, the `home` agent; owner
//! 2026-10-12): what the user keeps across every fantastic they run, in the home dir:
//!
//! ```text
//!   <home>/
//!   └── fantastics/                0700   one FOLDER per registered fantastic
//!       └── <guid | name>/         0700   the kernel's guid, or the name given it
//!           └── fantastic.yaml     0600   {guid, name, path, pid, canvas, stored_at, last_seen}
//! ```
//!
//! A folder is found by the `guid` in its `fantastic.yaml`, never by its name, so
//! a rename keeps it. This is what a local manager of fantastics reads: `path`
//! (the project dir), `pid` (the process that wrote it last), `canvas` (the URL
//! this run serves, `null` when none — set by the binary when it serves one).
//!
//! THIS fantastic's folder follows ONE switch, the record's `register_home_folder`
//! (absent = off): `true` writes the folder, `false` removes it. THE RECORD IS THE
//! TRUTH and lands on disk FIRST (the record writer drained), the home after it;
//! every boot makes the home match the record — on, the folder is written again
//! (`last_seen` and `pid` move, a folder removed meanwhile comes back); off, a
//! folder of this guid left behind is removed. A crash between the two writes
//! is healed by the next boot. Its NAME is the record's `home_folder_name` (absent = the guid);
//! naming it renames the folder. At a clean stop (the kernel's `shutdown`) an
//! existing folder's `pid` and `canvas` are set to `null`: a stopped fantastic
//! reads as stopped from the file alone (a killed one still names its last pid).
//!
//! Its verbs are declared in [`verbs`] (`reflect` renders them), its record in [`record`]; it is drawn by its
//! renderer (`home_renderer.js`, compiled in, no record field), which calls its verbs
//! directly.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal::{refusal, refusal_hint, with, BAD_ARG, NOT_FOUND};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

use crate::{is_staged, private, private_dirs, read_private, write_private};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "user_store.tools";

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text; how to call it is rendered from its
/// declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

/// Its renderer (an ES module, `export function mount(ctx)`): the switch and name and the
/// stored locations.
const RENDERER: &str = include_str!("home_renderer.js");

/// The record field holding the switch; absent or anything but `true` = off.
pub const SWITCH: &str = "register_home_folder";

/// The record field holding this fantastic's folder name; absent = its guid.
pub const NAME: &str = "home_folder_name";

/// The file in each fantastic's folder.
pub const INFO: &str = "fantastic.yaml";

/// The fantastics dir under the home.
pub fn fantastics_dir(home: &Path) -> PathBuf {
    home.join("fantastics")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn io(p: &Path) -> impl Fn(std::io::Error) -> Value + '_ {
    move |e| refusal(BAD_ARG, format!("user_store: {}: {e}", p.display()))
}

/// `work` on the home, off the threads the agents share.
async fn at_home<T: Send + 'static>(
    place: &Arc<Place>,
    work: impl FnOnce(&Place) -> T + Send + 'static,
) -> T {
    let place = Arc::clone(place);
    fantastic_fs::off(move || work(&place)).await
}

/// This fantastic as the kernel says it is, read per call: the root's `guid`,
/// and the switch and name off the agent's own record.
#[derive(Clone)]
struct Me {
    guid: Option<String>,
    on: bool,
    name: Option<String>,
}

impl Me {
    fn of(agent_id: &AgentId, kernel: &Kernel) -> Self {
        let guid = kernel
            .root()
            .and_then(|r| {
                r.record()
                    .meta
                    .get("guid")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|g| !g.is_empty());
        let meta = kernel
            .resolve_target(agent_id.as_str())
            .map(|a| a.record().meta.clone())
            .unwrap_or_default();
        Self {
            guid,
            on: meta.get(SWITCH) == Some(&Value::Bool(true)),
            name: meta
                .get(NAME)
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty())
                .map(str::to_string),
        }
    }

    fn guid(&self) -> Result<&str, Value> {
        self.guid
            .as_deref()
            .ok_or_else(|| refusal(NOT_FOUND, crate::REFUSALS.text("no_guid")))
    }

    /// The folder's name: the one given, else the guid.
    fn folder(&self) -> Result<String, Value> {
        Ok(self.name.clone().unwrap_or(self.guid()?.to_string()))
    }
}

/// The store. `here` is this fantastic's state folder, fixed by the binary;
/// `canvas` the URL this run serves, set by the binary (RAM: a run's, never a record's).
#[derive(Clone)]
pub struct UserStore {
    place: Arc<Place>,
}

/// Where this fantastic's folder lives, and the run's canvas: what a step after the
/// record write reaches (#795).
struct Place {
    home: Result<PathBuf, String>,
    here: PathBuf,
    canvas: Mutex<Option<String>>,
}

impl UserStore {
    /// `home`: the resolved home dir (or why there is none); `here`: this fantastic's state folder.
    pub fn new(home: Result<PathBuf, String>, here: PathBuf) -> Self {
        Self {
            place: Arc::new(Place {
                home,
                here,
                canvas: Mutex::new(None),
            }),
        }
    }
}

impl Place {
    fn home(&self) -> Result<&Path, Value> {
        self.home
            .as_deref()
            .map_err(|e| refusal(NOT_FOUND, format!("user_store: {e}")))
    }

    /// Every fantastic's folder with its `fantastic.yaml`, oldest stored first. A
    /// folder without one is not a fantastic's.
    fn folders(&self) -> Result<Vec<(PathBuf, Value)>, Value> {
        let dir = fantastics_dir(self.home()?);
        if !dir.exists() {
            return Ok(Vec::new());
        }
        private(&dir, true)?;
        let mut out = Vec::new();
        for e in fs::read_dir(&dir).map_err(io(&dir))?.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let Some(bytes) = read_private(&p.join(INFO))? else {
                continue;
            };
            let Ok(v) = fantastic_kernel::yaml_io::load(&String::from_utf8_lossy(&bytes)) else {
                continue;
            };
            out.push((p, v));
        }
        out.sort_by_key(|(_, v)| v["stored_at"].as_u64().unwrap_or(0));
        Ok(out)
    }

    /// The folder whose `fantastic.yaml` names `guid`.
    fn find(&self, guid: &str) -> Result<Option<PathBuf>, Value> {
        Ok(self
            .folders()?
            .into_iter()
            .find(|(_, v)| v["guid"] == guid)
            .map(|(p, _)| p))
    }

    fn locations(&self, me: &Me) -> Result<Vec<Value>, Value> {
        Ok(self
            .folders()?
            .into_iter()
            .map(|(p, mut v)| {
                let path = v["path"].as_str().unwrap_or("").to_string();
                let here = me.guid.is_some() && v["guid"].as_str() == me.guid.as_deref();
                if let Some(o) = v.as_object_mut() {
                    o.insert(
                        "folder".into(),
                        json!(p.file_name().and_then(|s| s.to_str()).unwrap_or("")),
                    );
                    o.insert("here".into(), json!(here));
                    o.insert("exists".into(), json!(Path::new(&path).is_dir()));
                }
                v
            })
            .collect())
    }

    fn list(&self, me: &Me) -> Result<Value, Value> {
        let home = self.home()?;
        let locations = self.locations(me)?;
        let folder = locations
            .iter()
            .find(|l| l["here"] == true)
            .map(|l| l["folder"].clone());
        Ok(json!({
            "home": home.display().to_string(),
            "here": {"path": self.here.display().to_string(), "guid": me.guid, "name": me.name,
                     "folder": folder, "stored": folder.is_some(), SWITCH: me.on},
            "locations": locations,
        }))
    }

    /// Write this fantastic's folder: found by its guid and renamed to its name
    /// (or guid) when that differs, created when missing; a folder of that name
    /// that is another's is refused. `stored_at` kept; `last_seen`, `pid` and
    /// `canvas` now.
    fn write_here(&self, me: &Me) -> Result<Value, Value> {
        let (target, at) = self.place(me)?;
        let (home, guid, name) = (self.home()?, me.guid()?, me.folder()?);
        if let Some(at) = at.filter(|a| *a != target) {
            fs::rename(&at, &target).map_err(io(&target))?;
        }
        private_dirs(home, &target)?;
        let file = target.join(INFO);
        let was = read_private(&file)?
            .and_then(|b| fantastic_kernel::yaml_io::load(&String::from_utf8_lossy(&b)).ok());
        let t = now();
        let stored_at = was
            .as_ref()
            .and_then(|w| w["stored_at"].as_u64())
            .unwrap_or(t);
        let canvas = self.canvas.lock().expect("canvas poisoned").clone();
        let info = json!({
            "guid": guid, "name": me.name, "path": self.here.display().to_string(),
            "pid": std::process::id(), "canvas": canvas, "stored_at": stored_at, "last_seen": t,
        });
        write_private(&file, fantastic_kernel::yaml_io::dump(&info).as_bytes())?;
        let mut out = info;
        with(&mut out, "folder", json!(name));
        Ok(out)
    }

    /// Where this fantastic's folder goes, and where it is now — refused, touching
    /// nothing, when there is no home or guid, or the name is another's folder.
    fn place(&self, me: &Me) -> Result<(PathBuf, Option<PathBuf>), Value> {
        let name = me.folder()?;
        let target = fantastics_dir(self.home()?).join(&name);
        let at = self.find(me.guid()?)?;
        if target.exists() && at.as_ref() != Some(&target) {
            let mut r = refusal(
                BAD_ARG,
                crate::REFUSALS.render("folder_taken", &[("name", &format!("{name:?}"))]),
            );
            with(&mut r, "arg", json!("name"));
            return Err(r);
        }
        Ok((target, at))
    }

    /// Remove a fantastic's folder: its `fantastic.yaml` (and what a write of it cut short
    /// left), then the folder — one holding anything else is refused, never emptied.
    fn remove_folder(dir: &Path) -> Result<(), Value> {
        let file = dir.join(INFO);
        let (staged, others): (Vec<String>, Vec<String>) = fs::read_dir(dir)
            .map_err(io(dir))?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != INFO)
            .partition(|n| is_staged(n, INFO));
        if !others.is_empty() {
            return Err(refusal(
                BAD_ARG,
                crate::REFUSALS.render(
                    "holds_more",
                    &[
                        ("dir", &dir.display().to_string()),
                        ("info", INFO),
                        ("others", &others.join(", ")),
                    ],
                ),
            ));
        }
        for f in staged.iter().map(|n| dir.join(n)) {
            fs::remove_file(&f).map_err(io(&f))?;
        }
        fs::remove_file(&file).map_err(io(&file))?;
        fs::remove_dir(dir).map_err(io(dir))
    }

    /// The canvas this run serves (`null`: none): kept for the run, and with the
    /// switch on written into the folder at once.
    fn set_canvas(&self, me: &Me, url: Option<String>) -> Result<Value, Value> {
        let was = std::mem::replace(
            &mut *self.canvas.lock().expect("canvas poisoned"),
            url.clone(),
        );
        let mut out = json!({"canvas": url});
        if me.on {
            match self.write_here(me) {
                Ok(s) => with(&mut out, "stored", s),
                Err(e) => {
                    *self.canvas.lock().expect("canvas poisoned") = was;
                    return Err(e);
                }
            }
        }
        Ok(out)
    }

    fn unstore(&self, me: &Me, guid: &str) -> Result<Value, Value> {
        if me.guid.as_deref() == Some(guid) {
            let mut r = refusal_hint(
                BAD_ARG,
                crate::REFUSALS.render(
                    "unstore_self",
                    &[("guid", &guid.to_string()), ("switch", SWITCH)],
                ),
                format!("send {{\"type\": \"{SWITCH}\", \"value\": false}}"),
            );
            with(&mut r, "arg", json!("guid"));
            return Err(r);
        }
        let Some(dir) = self.find(guid)? else {
            let mut r = refusal(
                NOT_FOUND,
                crate::REFUSALS.render("unstore_missing", &[("guid", &guid.to_string())]),
            );
            with(&mut r, "arg", json!("guid"));
            return Err(r);
        };
        Self::remove_folder(&dir)?;
        Ok(json!({"unstored": guid}))
    }

    fn unstore_others(&self, me: &Me) -> Result<Value, Value> {
        let mut gone = Vec::new();
        for (dir, v) in self.folders()? {
            if me.guid.is_some() && v["guid"].as_str() == me.guid.as_deref() {
                continue;
            }
            Self::remove_folder(&dir)?;
            gone.push(v["guid"].clone());
        }
        Ok(json!({"unstored": gone}))
    }

    /// At a clean stop, with the switch on: an existing folder says the run is
    /// over — `pid` and `canvas` null, `last_seen` now. A folder removed meanwhile
    /// stays removed. The run's canvas is forgotten.
    fn shutdown(&self, me: &Me) -> Result<Value, Value> {
        *self.canvas.lock().expect("canvas poisoned") = None;
        if !me.on {
            return Ok(json!({"stopped": false}));
        }
        let Some(dir) = self.find(me.guid()?)? else {
            return Ok(json!({"stopped": false}));
        };
        let file = dir.join(INFO);
        let Some(bytes) = read_private(&file)? else {
            return Ok(json!({"stopped": false}));
        };
        let mut info = fantastic_kernel::yaml_io::load(&String::from_utf8_lossy(&bytes))
            .map_err(|e| refusal(BAD_ARG, format!("user_store: {}: {e}", file.display())))?;
        if let Some(o) = info.as_object_mut() {
            o.insert("pid".into(), Value::Null);
            o.insert("canvas".into(), Value::Null);
            o.insert("last_seen".into(), json!(now()));
        }
        write_private(&file, fantastic_kernel::yaml_io::dump(&info).as_bytes())?;
        Ok(json!({"stopped": true}))
    }

    /// On boot, with the switch on: this fantastic's folder written again. The
    /// reply is the boot's outcome — a home that cannot be written answers its
    /// refusal.
    ///
    /// Off, a folder of this guid left by a stop between the record and the home
    /// is removed — the record is the truth; every boot makes the home match it.
    /// Off with no such folder (or no home, no guid), a boot touches nothing.
    fn boot(&self, me: &Me) -> Reply {
        if !me.on {
            let at = match (self.home(), me.guid()) {
                (Ok(_), Ok(g)) => self.find(g),
                _ => return None,
            };
            return match at {
                Ok(None) => None,
                Ok(Some(d)) => {
                    Some(Self::remove_folder(&d).map_or_else(|r| r, |()| json!({"unstored": true})))
                }
                Err(r) => Some(r),
            };
        }
        Some(
            self.write_here(me)
                .map_or_else(|r| r, |info| json!({"stored": info})),
        )
    }

    fn reflect(&self, me: &Me) -> Value {
        json!({
            "handler_module": HANDLER_MODULE,
            "sentence": MAN,
            "home": self.home.as_ref().map(|h| h.display().to_string()).ok(),
            "here": self.here.display().to_string(),
            SWITCH: me.on,
            NAME: me.name,
        })
    }
}

impl UserStore {
    /// THE RECORD FIRST, ON DISK: `key` patched and the record writer drained, so
    /// the switch or name has landed before the home is touched; then `then`. The
    /// write is a call (#795): `then` runs with its settle, nothing waits for it. A
    /// crash after it leaves a record the next boot makes the home match.
    async fn persist<F, Fut>(
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
        key: &str,
        value: Value,
        then: F,
    ) where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        // its own field, written as itself
        let mut patch = serde_json::Map::new();
        patch.insert(key.to_string(), value);
        let k = Arc::clone(kernel);
        kernel
            .write_own(agent_id, patch, move |_| async move {
                k.flush_records().await;
                then().await;
            })
            .await;
    }

    /// Settle the deferred verb `d` with `out` (a refusal as its answer).
    fn settle(kernel: &Kernel, d: fantastic_kernel::Deferred, out: Result<Value, Value>) {
        let v = out.unwrap_or_else(|r| r);
        kernel.settle_deferred(
            d.pid(),
            fantastic_kernel::Outcome::of_reply(Some(d.pid()), v),
        );
    }

    /// The switch: checked against the home first (no home, no guid, a taken name:
    /// refused, nothing touched), then the RECORD lands (the verb defers until it
    /// has, #795), then the home follows — a home write that fails puts the switch
    /// back.
    async fn register_home_folder(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
        me: &Me,
        on: bool,
    ) -> Result<Value, Value> {
        let set = Me {
            guid: me.guid.clone(),
            on,
            name: me.name.clone(),
        };
        let wanted = set.clone();
        let at = at_home(&self.place, move |p| {
            if wanted.on {
                Ok(p.place(&wanted)?.1)
            } else {
                p.find(wanted.guid()?)
            }
        })
        .await?;
        let d = kernel.defer()?;
        let (place, id, k, was) = (
            Arc::clone(&self.place),
            agent_id.clone(),
            Arc::clone(kernel),
            me.on,
        );
        Self::persist(
            agent_id,
            kernel,
            SWITCH,
            Value::Bool(on),
            move || async move {
                let done = at_home(&place, move |p| {
                    if on {
                        p.write_here(&set).map(|s| json!({"stored": s}))
                    } else {
                        at.as_deref()
                            .map_or(Ok(()), Place::remove_folder)
                            .map(|()| json!({"unstored": at.is_some()}))
                    }
                })
                .await;
                match done {
                    Ok(mut out) => {
                        with(&mut out, SWITCH, Value::Bool(on));
                        Self::settle(&k, d, Ok(out));
                    }
                    Err(e) => {
                        let k2 = Arc::clone(&k);
                        Self::persist(&id, &k, SWITCH, Value::Bool(was), move || async move {
                            Self::settle(&k2, d, Err(e));
                        })
                        .await;
                    }
                }
            },
        )
        .await;
        Ok(Value::Null)
    }

    /// The name: with the switch on, checked against the home first (a taken name:
    /// refused, nothing touched), then the RECORD lands (the verb defers until it
    /// has, #795), then the folder is renamed — a rename that fails puts the name
    /// back. `null` = the guid.
    async fn name_home_folder(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
        me: &Me,
        name: Option<String>,
    ) -> Result<Value, Value> {
        let named = Me {
            guid: me.guid.clone(),
            on: me.on,
            name: name.clone(),
        };
        let mut out = json!({"name": name, "folder": named.folder()?});
        if me.on {
            let me = named.clone();
            at_home(&self.place, move |p| p.place(&me).map(drop)).await?;
        }
        let d = kernel.defer()?;
        let (place, id, k, on, was) = (
            Arc::clone(&self.place),
            agent_id.clone(),
            Arc::clone(kernel),
            me.on,
            me.name.clone(),
        );
        Self::persist(
            agent_id,
            kernel,
            NAME,
            name.map_or(Value::Null, Value::String),
            move || async move {
                if !on {
                    return Self::settle(&k, d, Ok(out));
                }
                match at_home(&place, move |p| p.write_here(&named)).await {
                    Ok(s) => {
                        with(&mut out, "stored", s);
                        Self::settle(&k, d, Ok(out));
                    }
                    Err(e) => {
                        let k2 = Arc::clone(&k);
                        Self::persist(
                            &id,
                            &k,
                            NAME,
                            was.map_or(Value::Null, Value::String),
                            move || async move {
                                Self::settle(&k2, d, Err(e));
                            },
                        )
                        .await;
                    }
                }
            },
        )
        .await;
        Ok(Value::Null)
    }
}

#[async_trait]
impl Handler for UserStore {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The home drawn (`home_renderer.js`).
    fn renderer(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let me = Me::of(agent_id, kernel);
        let out = match call {
            verbs::Call::Boot(_) => return Ok(at_home(&self.place, move |p| p.boot(&me)).await),
            verbs::Call::Reflect(_) => return Ok(Some(self.place.reflect(&me))),
            verbs::Call::List(_) => at_home(&self.place, move |p| p.list(&me)).await,
            verbs::Call::RegisterHomeFolder(a) => {
                self.register_home_folder(agent_id, kernel, &me, a.value)
                    .await
            }
            verbs::Call::NameHomeFolder(a) => {
                self.name_home_folder(agent_id, kernel, &me, a.name).await
            }
            verbs::Call::SetCanvas(a) => {
                at_home(&self.place, move |p| p.set_canvas(&me, a.url)).await
            }
            verbs::Call::Unstore(a) => at_home(&self.place, move |p| p.unstore(&me, &a.guid)).await,
            verbs::Call::UnstoreOthers(_) => {
                at_home(&self.place, move |p| p.unstore_others(&me)).await
            }
            verbs::Call::Shutdown(_) => at_home(&self.place, move |p| p.shutdown(&me)).await,
        };
        Ok(Some(out.unwrap_or_else(|r| r)))
    }

    /// Deleting the agent never deletes what the user stored.
    async fn on_delete(
        &self,
        _agent_id: &AgentId,
        _kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use fantastic_kernel::agent::Agent;
    use serde_json::Map;

    use super::*;

    fn home() -> PathBuf {
        let d = tempfile::tempdir().unwrap().keep();
        d.join("home")
    }

    fn agent(id: &str, hm: Option<&str>, parent: Option<&str>, meta: Value) -> Arc<Agent> {
        Agent::new(
            AgentId::from(id),
            hm.map(str::to_string),
            parent.map(AgentId::from),
            meta.as_object().cloned().unwrap_or_default(),
            PathBuf::new(),
            false,
        )
    }

    /// One fantastic: a root carrying `guid` (`None`: no guid) and a `user_store`
    /// whose record is `meta` — what a boot hydrates from disk.
    fn fantastic(store: &UserStore, guid: Option<&str>, meta: Value) -> (Arc<Kernel>, AgentId) {
        let mut k = Kernel::new();
        k.bundles.register(HANDLER_MODULE, store.clone());
        let k = Arc::new(k);
        let root = agent(
            "kernel_state",
            None,
            None,
            guid.map_or(json!({}), |g| json!({"guid": g})),
        );
        fantastic_kernel::test_support::register(&k, Arc::clone(&root));
        k.set_root(root);
        let id = AgentId::from("user_store");
        fantastic_kernel::test_support::register(
            &k,
            agent(
                "user_store",
                Some(HANDLER_MODULE),
                Some("kernel_state"),
                meta,
            ),
        );
        (k, id)
    }

    async fn call(_s: &UserStore, k: &Arc<Kernel>, id: &AgentId, p: Value) -> Value {
        // THROUGH A DISPATCH, `s` the agent's bundle: the call is checked against the
        // declared verbs, its own record writes are its own calls, and a verb that
        // defers until its write settled answers then (#795)
        fantastic_kernel::test_support::send_settled(
            k,
            vec![fantastic_kernel::Item::new(id.clone(), p)],
        )
        .await
        .remove(0)
        .result
    }

    fn info(h: &Path, folder: &str) -> Option<Value> {
        let f = fantastics_dir(h).join(folder).join(INFO);
        f.exists()
            .then(|| fantastic_kernel::yaml_io::load(&fs::read_to_string(f).unwrap()).unwrap())
    }

    fn folders(h: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(fantastics_dir(h))
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn meta(k: &Kernel, id: &AgentId) -> Map<String, Value> {
        k.resolve_target(id.as_str()).unwrap().record().meta.clone()
    }

    #[tokio::test]
    async fn off_by_default_a_boot_writes_nothing() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("p"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        assert_eq!(
            call(&s, &k, &id, json!({"type": "boot"})).await,
            Value::Null
        );
        assert!(!h.exists(), "an off boot creates nothing in the home");
        let r = call(&s, &k, &id, json!({"type": "reflect"})).await;
        assert_eq!(
            (r[SWITCH].clone(), r[NAME].clone()),
            (json!(false), Value::Null)
        );
        let l = call(&s, &k, &id, json!({"type": "list"})).await;
        assert_eq!(l["here"]["guid"], "g-1");
        assert_eq!(
            (l["here"]["stored"].clone(), l["here"]["folder"].clone()),
            (json!(false), Value::Null)
        );
        assert!(!h.exists(), "a list creates nothing");
    }

    #[tokio::test]
    async fn on_writes_a_folder_named_by_the_guid_off_removes_it() {
        let h = home();
        // `here` is a state folder: the stored location exists while it is a directory
        let here = h.parent().unwrap().join("proj");
        let s = UserStore::new(Ok(h.clone()), here.clone());
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        let r = call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        assert_eq!(r[SWITCH], true, "{r}");
        let l = call(&s, &k, &id, json!({"type": "list"})).await;
        assert_eq!(l["locations"][0]["exists"], false, "no such folder yet");
        std::fs::create_dir_all(&here).unwrap();
        let l = call(&s, &k, &id, json!({"type": "list"})).await;
        assert_eq!(l["locations"][0]["exists"], true, "a directory");
        assert_eq!(r["stored"]["folder"], "g-1");
        assert_eq!(folders(&h), vec!["g-1"], "one folder, named by the guid");
        let i = info(&h, "g-1").expect("fantastic.yaml in it");
        assert_eq!(i["guid"], "g-1");
        assert_eq!(i["name"], Value::Null);
        assert_eq!(i["path"], json!(here.display().to_string()));
        assert_eq!(i["pid"], json!(std::process::id()));
        assert_eq!(i["canvas"], Value::Null, "no canvas served");
        assert!(i["stored_at"].as_u64().is_some() && i["last_seen"].as_u64().is_some());
        for (p, dir) in [
            (fantastics_dir(&h), true),
            (fantastics_dir(&h).join("g-1"), true),
            (fantastics_dir(&h).join("g-1").join(INFO), false),
        ] {
            assert_eq!(
                crate::sys::mode_of(&p).unwrap(),
                if dir { 0o700 } else { 0o600 },
                "{}",
                p.display()
            );
        }
        assert_eq!(meta(&k, &id)[SWITCH], true, "the switch is on the record");
        let l = call(&s, &k, &id, json!({"type": "list"})).await;
        assert_eq!(l["here"]["folder"], "g-1");
        assert_eq!(l["locations"][0]["here"], true);

        let r = call(&s, &k, &id, json!({"type": SWITCH, "value": false})).await;
        assert_eq!(r, json!({"unstored": true, SWITCH: false}));
        assert_eq!(meta(&k, &id)[SWITCH], false);
        assert!(folders(&h).is_empty(), "off removes the folder");
        assert_eq!(
            call(&s, &k, &id, json!({"type": SWITCH, "value": false})).await["unstored"],
            false
        );
    }

    #[tokio::test]
    async fn a_boot_with_the_switch_on_writes_the_folder_again() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        // a restart: the record comes back from disk with the switch on and a name
        let (k, id) = fantastic(&s, Some("g-1"), json!({SWITCH: true, NAME: "work"}));
        let r = call(&s, &k, &id, json!({"type": "boot"})).await;
        assert_eq!(r["stored"]["folder"], "work", "{r}");
        let first = info(&h, "work").expect("written on boot, under its name");
        assert_eq!(first["name"], "work");
        call(&s, &k, &id, json!({"type": "boot"})).await;
        let again = info(&h, "work").unwrap();
        assert_eq!(again["stored_at"], first["stored_at"], "stored_at kept");
        assert!(again["last_seen"].as_u64() >= first["last_seen"].as_u64());
        fs::remove_dir_all(fantastics_dir(&h).join("work")).unwrap();
        call(&s, &k, &id, json!({"type": "boot"})).await;
        assert!(
            info(&h, "work").is_some(),
            "a removed folder comes back while the switch is on"
        );
    }

    #[tokio::test]
    async fn naming_renames_the_folder_and_null_gives_the_guid_back() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        let stored_at = info(&h, "g-1").unwrap()["stored_at"].clone();
        let r = call(
            &s,
            &k,
            &id,
            json!({"type": "name_home_folder", "name": "my-app"}),
        )
        .await;
        assert_eq!(
            (r["name"].clone(), r["folder"].clone()),
            (json!("my-app"), json!("my-app")),
            "{r}"
        );
        assert_eq!(folders(&h), vec!["my-app"], "renamed, not copied");
        let i = info(&h, "my-app").unwrap();
        assert_eq!(
            (i["name"].clone(), i["guid"].clone()),
            (json!("my-app"), json!("g-1"))
        );
        assert_eq!(i["stored_at"], stored_at, "the same folder, moved");
        assert_eq!(meta(&k, &id)[NAME], "my-app");
        assert_eq!(
            call(&s, &k, &id, json!({"type": "reflect"})).await[NAME],
            "my-app"
        );

        let r = call(
            &s,
            &k,
            &id,
            json!({"type": "name_home_folder", "name": null}),
        )
        .await;
        assert_eq!(r["folder"], "g-1", "{r}");
        assert_eq!(folders(&h), vec!["g-1"]);
        assert_eq!(info(&h, "g-1").unwrap()["name"], Value::Null);
        assert_eq!(meta(&k, &id)[NAME], Value::Null);
    }

    #[tokio::test]
    async fn naming_while_off_only_records_the_name_switching_on_uses_it() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        let r = call(
            &s,
            &k,
            &id,
            json!({"type": "name_home_folder", "name": "later"}),
        )
        .await;
        assert_eq!(r, json!({"name": "later", "folder": "later"}));
        assert!(!h.exists(), "off: nothing written");
        call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        assert_eq!(folders(&h), vec!["later"]);
    }

    #[tokio::test]
    async fn a_bad_or_taken_name_is_refused_and_nothing_moves() {
        let h = home();
        let sa = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("a"));
        let sb = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("b"));
        let (ka, a) = fantastic(&sa, Some("g-a"), json!({}));
        let (kb, b) = fantastic(&sb, Some("g-b"), json!({}));
        call(&sa, &ka, &a, json!({"type": SWITCH, "value": true})).await;
        call(&sb, &kb, &b, json!({"type": SWITCH, "value": true})).await;
        call(
            &sb,
            &kb,
            &b,
            json!({"type": "name_home_folder", "name": "bee"}),
        )
        .await;
        for bad in [
            json!("../up"),
            json!("a b"),
            json!("-x"),
            json!(7),
            json!("x".repeat(65)),
        ] {
            let r = call(
                &sa,
                &ka,
                &a,
                json!({"type": "name_home_folder", "name": bad}),
            )
            .await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some(BAD_ARG), Some("name")),
                "{bad}: {r}"
            );
        }
        // another fantastic's folder, by name or by guid
        for taken in ["bee", "g-b"] {
            fs::create_dir_all(fantastics_dir(&h).join("g-b")).ok();
            let r = call(
                &sa,
                &ka,
                &a,
                json!({"type": "name_home_folder", "name": taken}),
            )
            .await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some(BAD_ARG), Some("name")),
                "{taken}: {r}"
            );
            let _ = fs::remove_dir(fantastics_dir(&h).join("g-b"));
        }
        assert_eq!(folders(&h), vec!["bee", "g-a"], "nothing moved");
        assert!(!meta(&ka, &a).contains_key(NAME), "the record untouched");
    }

    #[tokio::test]
    async fn the_folder_is_found_by_its_guid_not_its_name() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({SWITCH: true}));
        call(&s, &k, &id, json!({"type": "boot"})).await;
        // renamed by hand: the next write finds it by guid and puts it back
        fs::rename(
            fantastics_dir(&h).join("g-1"),
            fantastics_dir(&h).join("moved"),
        )
        .unwrap();
        call(&s, &k, &id, json!({"type": "boot"})).await;
        assert_eq!(folders(&h), vec!["g-1"]);
    }

    #[tokio::test]
    async fn the_canvas_is_the_runs_and_written_with_the_switch_on() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        let url = "http://127.0.0.1:8123/canvas_page/file/index.html";
        assert_eq!(
            call(&s, &k, &id, json!({"type": "set_canvas", "url": url})).await,
            json!({"canvas": url})
        );
        assert!(!h.exists(), "off: kept for the run, nothing written");
        call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        assert_eq!(info(&h, "g-1").unwrap()["canvas"], url);
        let r = call(&s, &k, &id, json!({"type": "set_canvas", "url": null})).await;
        assert_eq!(r["stored"]["canvas"], Value::Null, "{r}");
        assert_eq!(info(&h, "g-1").unwrap()["canvas"], Value::Null);
        assert!(!meta(&k, &id).contains_key("canvas"), "never on the record");
        // `url` is optional: absent means none, the same as null
        assert_eq!(
            call(&s, &k, &id, json!({"type": "set_canvas", "url": url})).await["canvas"],
            url
        );
        let r = call(&s, &k, &id, json!({"type": "set_canvas"})).await;
        assert_eq!(r["stored"]["canvas"], Value::Null, "{r}");
        assert_eq!(info(&h, "g-1").unwrap()["canvas"], Value::Null);
        for bad in [
            json!({"type": "set_canvas", "url": ""}),
            json!({"type": "set_canvas", "url": 1}),
        ] {
            assert_eq!(call(&s, &k, &id, bad.clone()).await["arg"], "url", "{bad}");
        }
    }

    #[tokio::test]
    async fn unstore_removes_anothers_folder_never_this_ones_nor_a_full_one() {
        let h = home();
        let sa = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("a"));
        let (ka, a) = fantastic(&sa, Some("g-a"), json!({}));
        for g in ["g-b", "g-c", "g-d"] {
            let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join(g));
            let (k, id) = fantastic(&s, Some(g), json!({}));
            call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        }
        call(&sa, &ka, &a, json!({"type": SWITCH, "value": true})).await;
        assert_eq!(
            call(&sa, &ka, &a, json!({"type": "unstore", "guid": "g-b"})).await,
            json!({"unstored": "g-b"})
        );
        assert_eq!(
            call(&sa, &ka, &a, json!({"type": "unstore", "guid": "g-b"})).await["reason"],
            NOT_FOUND
        );
        assert_eq!(
            call(&sa, &ka, &a, json!({"type": "unstore"})).await["arg"],
            "guid"
        );
        let r = call(&sa, &ka, &a, json!({"type": "unstore", "guid": "g-a"})).await;
        assert!(r["hint"].as_str().unwrap().contains(SWITCH), "{r}");
        // a folder holding something else is refused, never emptied
        fs::write(fantastics_dir(&h).join("g-c").join("notes.txt"), "mine").unwrap();
        assert_eq!(
            call(&sa, &ka, &a, json!({"type": "unstore", "guid": "g-c"})).await["reason"],
            BAD_ARG
        );
        assert!(fantastics_dir(&h).join("g-c").join("notes.txt").exists());
        assert!(
            info(&h, "g-c").is_some(),
            "its fantastic.yaml untouched too"
        );
        fs::remove_file(fantastics_dir(&h).join("g-c").join("notes.txt")).unwrap();
        let mut gone = call(&sa, &ka, &a, json!({"type": "unstore_others"})).await["unstored"]
            .as_array()
            .unwrap()
            .clone();
        gone.sort_by_key(|g| g.to_string());
        assert_eq!(gone, vec![json!("g-c"), json!("g-d")]);
        assert_eq!(folders(&h), vec!["g-a"]);
    }

    #[tokio::test]
    async fn a_clean_stop_nulls_pid_and_canvas_and_the_next_boot_fills_them() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({SWITCH: true}));
        call(
            &s,
            &k,
            &id,
            json!({"type": "set_canvas", "url": "http://127.0.0.1:9/canvas_page/file/index.html"}),
        )
        .await;
        let before = info(&h, "g-1").unwrap();
        assert!(before["pid"].is_u64() && before["canvas"].is_string());
        // the kernel's stop tells it: the bundle advertises the verb
        assert!(fantastic_kernel::Handler::verbs(&s)
            .iter()
            .any(|v| v.name == "shutdown"));
        assert_eq!(
            call(&s, &k, &id, json!({"type": "shutdown"})).await,
            json!({"stopped": true})
        );
        let after = info(&h, "g-1").unwrap();
        assert_eq!(
            (after["pid"].clone(), after["canvas"].clone()),
            (Value::Null, Value::Null)
        );
        assert_eq!(
            (
                after["guid"].clone(),
                after["stored_at"].clone(),
                after["path"].clone()
            ),
            (
                before["guid"].clone(),
                before["stored_at"].clone(),
                before["path"].clone()
            )
        );
        // the next start fills the pid again; no canvas until one is served
        call(&s, &k, &id, json!({"type": "boot"})).await;
        let next = info(&h, "g-1").unwrap();
        assert_eq!(
            (next["pid"].clone(), next["canvas"].clone()),
            (json!(std::process::id()), Value::Null)
        );
        // a folder removed meanwhile stays removed; off touches nothing
        fs::remove_dir_all(fantastics_dir(&h).join("g-1")).unwrap();
        assert_eq!(
            call(&s, &k, &id, json!({"type": "shutdown"})).await,
            json!({"stopped": false})
        );
        assert!(folders(&h).is_empty());
        let (ko, ido) = fantastic(&s, Some("g-2"), json!({}));
        assert_eq!(
            call(&s, &ko, &ido, json!({"type": "shutdown"})).await,
            json!({"stopped": false})
        );
        assert!(folders(&h).is_empty());
    }

    #[tokio::test]
    async fn an_off_boot_removes_a_folder_left_by_a_stop_between_the_two_writes() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        // the record says off, but a folder of this guid is in the home
        let (on, on_id) = fantastic(&s, Some("g-1"), json!({SWITCH: true, NAME: "left"}));
        call(&s, &on, &on_id, json!({"type": "boot"})).await;
        let other = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("other"));
        let (ko, ido) = fantastic(&other, Some("g-2"), json!({SWITCH: true}));
        call(&other, &ko, &ido, json!({"type": "boot"})).await;
        let (k, id) = fantastic(&s, Some("g-1"), json!({SWITCH: false}));
        assert_eq!(
            call(&s, &k, &id, json!({"type": "boot"})).await,
            json!({"unstored": true})
        );
        assert_eq!(folders(&h), vec!["g-2"], "only this guid's folder goes");
        assert_eq!(
            call(&s, &k, &id, json!({"type": "boot"})).await,
            Value::Null,
            "nothing left: touches nothing"
        );
    }

    #[tokio::test]
    async fn a_home_write_that_fails_puts_the_switch_and_the_name_back() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        // the fantastics dir exists, private, but cannot be written into
        crate::private_dirs(&h, &fantastics_dir(&h)).unwrap();
        let ro = |mode| crate::sys::set_mode(&fantastics_dir(&h), mode).unwrap();
        ro(0o500);
        let r = call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        assert_eq!(r["reason"], BAD_ARG, "{r}");
        assert_eq!(meta(&k, &id)[SWITCH], false, "the switch is put back");
        ro(0o700);
        call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        ro(0o500);
        let r = call(
            &s,
            &k,
            &id,
            json!({"type": "name_home_folder", "name": "nope"}),
        )
        .await;
        assert_eq!(r["reason"], BAD_ARG, "{r}");
        assert_eq!(meta(&k, &id)[NAME], Value::Null, "the name is put back");
        ro(0o700);
        assert_eq!(folders(&h), vec!["g-1"]);
    }

    #[tokio::test]
    async fn a_bad_value_no_home_or_no_guid_leaves_the_switch_as_it_was() {
        let h = home();
        let here = h.parent().unwrap().join("proj");
        let s = UserStore::new(Ok(h.clone()), here.clone());
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        let r = call(&s, &k, &id, json!({"type": SWITCH})).await;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("missing_arg"), Some("value")),
            "{r}"
        );
        let r = call(&s, &k, &id, json!({"type": SWITCH, "value": "yes"})).await;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some(BAD_ARG), Some("value")),
            "{r}"
        );
        let none = UserStore::new(Err("neither FANTASTIC_HOME nor HOME is set".into()), here);
        let (kz, idz) = fantastic(&none, Some("g-1"), json!({}));
        assert_eq!(
            call(&none, &kz, &idz, json!({"type": SWITCH, "value": true})).await["reason"],
            NOT_FOUND
        );
        let (kn, idn) = fantastic(&s, None, json!({}));
        let r = call(&s, &kn, &idn, json!({"type": SWITCH, "value": true})).await;
        assert!(r["error"].as_str().unwrap().contains("guid"), "{r}");
        assert!(!h.exists());
        assert!(
            !meta(&k, &id).contains_key(SWITCH) && !meta(&kn, &idn).contains_key(SWITCH),
            "the records untouched"
        );
        // a boot with the switch on and no home answers the refusal
        let (k2, id2) = fantastic(&none, Some("g-2"), json!({SWITCH: true}));
        assert_eq!(
            call(&none, &k2, &id2, json!({"type": "boot"})).await["reason"],
            NOT_FOUND
        );
    }

    #[tokio::test]
    async fn the_switch_and_the_name_persist_as_updated_record_events() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let tap = Arc::clone(&seen);
        k.add_state_subscriber(Arc::new(move |ev: &Value, _| {
            tap.lock().unwrap().push(ev.clone())
        }));
        call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        call(
            &s,
            &k,
            &id,
            json!({"type": "name_home_folder", "name": "n"}),
        )
        .await;
        let changed: Vec<Value> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "updated" && e["agent_id"] == "user_store")
            .map(|e| e["changed"].clone())
            .collect();
        assert_eq!(
            changed,
            vec![json!([SWITCH]), json!([NAME])],
            "the loader persists each changed field"
        );
    }

    #[tokio::test]
    async fn the_entry_refuses_what_the_declaration_does_not_name() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        // an unknown verb answers the list; an unknown argument is named; a missing one too
        let r = call(&s, &k, &id, json!({"type": "nope"})).await;
        assert_eq!(r["reason"], "unhandled", "{r}");
        for verb in [
            "list",
            SWITCH,
            "name_home_folder",
            "set_canvas",
            "unstore",
            "unstore_others",
            "shutdown",
            "boot",
        ] {
            assert!(r["error"].as_str().unwrap().contains(verb), "{verb} in {r}");
        }
        for verb in ["list", "unstore_others", "boot", "shutdown"] {
            let r = call(&s, &k, &id, json!({"type": verb, "extra": 1})).await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some(BAD_ARG), Some("extra")),
                "{verb}: {r}"
            );
        }
        let r = call(&s, &k, &id, json!({"type": "unstore", "guid": 3})).await;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some(BAD_ARG), Some("guid")),
            "{r}"
        );
        for verb in verbs::VERBS {
            let r = call(&s, &k, &id, json!({"type": verb.name, "zzz_unknown": 1})).await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some(BAD_ARG), Some("zzz_unknown")),
                "{}: {r}",
                verb.name
            );
        }
        for (p, arg) in [
            (json!({"type": SWITCH}), "value"),
            (json!({"type": "unstore"}), "guid"),
        ] {
            let r = call(&s, &k, &id, p.clone()).await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some("missing_arg"), Some(arg)),
                "{p}: {r}"
            );
        }
        for (p, arg) in [
            (json!({"type": SWITCH, "value": "yes"}), "value"),
            (json!({"type": "name_home_folder", "name": "../up"}), "name"),
            (json!({"type": "set_canvas", "url": 1}), "url"),
        ] {
            let r = call(&s, &k, &id, p.clone()).await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some(BAD_ARG), Some(arg)),
                "{p}: {r}"
            );
        }
        // no name is the guid: the folder is named by it
        call(&s, &k, &id, json!({"type": SWITCH, "value": true})).await;
        let r = call(&s, &k, &id, json!({"type": "name_home_folder"})).await;
        assert_eq!(r["folder"], "g-1", "{r}");
        // the record declares its two fields and no other
        let bundle = &s as &dyn fantastic_kernel::Bundle;
        assert!(bundle
            .check_record(
                "update_agent",
                json!({SWITCH: true, NAME: "n"}).as_object().unwrap()
            )
            .is_ok());
        assert!(bundle
            .check_record("update_agent", json!({"stray": 1}).as_object().unwrap())
            .is_err());
        assert!(bundle
            .check_record("update_agent", json!({SWITCH: "yes"}).as_object().unwrap())
            .is_err());
    }

    // ─── a home that refuses ────────────────────────

    /// The switch on and stored, under `g-1`, with another fantastic `g-2` beside it.
    async fn two_stored(h: &Path) -> (UserStore, Arc<Kernel>, AgentId) {
        let other = UserStore::new(Ok(h.to_path_buf()), h.with_file_name("other"));
        let (ko, ido) = fantastic(&other, Some("g-2"), json!({SWITCH: true}));
        call(&other, &ko, &ido, json!({"type": "boot"})).await;
        let s = UserStore::new(Ok(h.to_path_buf()), h.with_file_name("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({SWITCH: true}));
        call(&s, &k, &id, json!({"type": "boot"})).await;
        assert_eq!(folders(h), vec!["g-1", "g-2"]);
        (s, k, id)
    }

    /// A folder or a file others can read is refused by every verb that looks into the home,
    /// with the command that makes it private again; no folder is read, moved or removed, and
    /// the record keeps its switch and name.
    #[tokio::test]
    async fn a_home_others_can_read_is_refused_and_left_alone() {
        let h = home();
        let (s, k, id) = two_stored(&h).await;
        let record = meta(&k, &id);
        let before = (info(&h, "g-1"), info(&h, "g-2"));
        let dir = fantastics_dir(&h);
        for (open, wide, tight) in [
            (dir.clone(), 0o755, 0o700),
            (dir.join("g-1").join(INFO), 0o644, 0o600),
        ] {
            crate::sys::set_mode(&open, wide).unwrap();
            for p in [
                json!({"type": "list"}),
                json!({"type": "boot"}),
                json!({"type": "shutdown"}),
                json!({"type": SWITCH, "value": false}),
                json!({"type": SWITCH, "value": true}),
                json!({"type": "name_home_folder", "name": "work"}),
                json!({"type": "set_canvas", "url": "http://127.0.0.1:1/x"}),
                json!({"type": "unstore", "guid": "g-2"}),
                json!({"type": "unstore_others"}),
            ] {
                let r = call(&s, &k, &id, p.clone()).await;
                assert_eq!(r["reason"], "unauthorized", "{p}: {r}");
                let said = format!("{} is readable by others", open.display());
                assert!(r["error"].as_str().unwrap().contains(&said), "{p}: {r}");
                let fix = crate::sys::private_fix(&open, wide == 0o755);
                assert_eq!(r["hint"], json!(fix), "{p}");
            }
            crate::sys::set_mode(&open, tight).unwrap();
            assert_eq!((info(&h, "g-1"), info(&h, "g-2")), before);
            assert_eq!(folders(&h), vec!["g-1", "g-2"]);
            assert_eq!(meta(&k, &id), record);
        }
        // private again: served again
        let l = call(&s, &k, &id, json!({"type": "list"})).await;
        assert_eq!(l["locations"].as_array().unwrap().len(), 2, "{l}");
    }

    /// With the switch off a boot removes a folder left behind: from a home it may not look
    /// into it answers the refusal, and the folder stays.
    #[tokio::test]
    async fn an_off_boot_answers_the_refusal_of_a_home_it_cannot_read() {
        let h = home();
        two_stored(&h).await;
        let s = UserStore::new(Ok(h.clone()), h.with_file_name("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({SWITCH: false}));
        crate::sys::set_mode(&fantastics_dir(&h), 0o755).unwrap();
        let r = call(&s, &k, &id, json!({"type": "boot"})).await;
        assert_eq!(r["reason"], "unauthorized", "{r}");
        crate::sys::set_mode(&fantastics_dir(&h), 0o700).unwrap();
        assert_eq!(folders(&h), vec!["g-1", "g-2"]);
    }

    /// A canvas that could not be written is not the run's either: the one before it is what
    /// the next write puts in the folder.
    #[tokio::test]
    async fn a_canvas_that_cannot_be_written_leaves_the_one_before() {
        let h = home();
        let (s, k, id) = two_stored(&h).await;
        let set = |url: &'static str| json!({"type": "set_canvas", "url": url});
        let r = call(&s, &k, &id, set("http://127.0.0.1:1/first")).await;
        assert_eq!(r["stored"]["canvas"], "http://127.0.0.1:1/first", "{r}");
        crate::sys::set_mode(&fantastics_dir(&h), 0o755).unwrap();
        let r = call(&s, &k, &id, set("http://127.0.0.1:2/second")).await;
        assert_eq!(r["reason"], "unauthorized", "{r}");
        assert!(r.get("canvas").is_none(), "{r}");
        crate::sys::set_mode(&fantastics_dir(&h), 0o700).unwrap();
        call(&s, &k, &id, json!({"type": "boot"})).await;
        assert_eq!(
            info(&h, "g-1").unwrap()["canvas"],
            "http://127.0.0.1:1/first"
        );
    }

    /// Switched off while its folder holds something of the user's: refused, the folder left
    /// as it is, and the switch stays on, so the record and the home still agree.
    #[tokio::test]
    async fn a_folder_that_cannot_be_removed_keeps_the_switch_on() {
        let h = home();
        let (s, k, id) = two_stored(&h).await;
        let notes = fantastics_dir(&h).join("g-1").join("notes.txt");
        fs::write(&notes, "mine").unwrap();
        let off = json!({"type": SWITCH, "value": false});
        let r = call(&s, &k, &id, off.clone()).await;
        assert_eq!(r["reason"], BAD_ARG, "{r}");
        assert!(r["error"].as_str().unwrap().contains("notes.txt"), "{r}");
        assert_eq!(meta(&k, &id)[SWITCH], true, "the switch is put back");
        assert_eq!(fs::read_to_string(&notes).unwrap(), "mine");
        assert!(info(&h, "g-1").is_some());
        fs::remove_file(&notes).unwrap();
        let r = call(&s, &k, &id, off).await;
        assert_eq!(r["unstored"], true, "{r}");
        assert_eq!(folders(&h), vec!["g-2"]);
    }

    /// With no home, or no guid to name the folder by, each verb that needs it says which one
    /// is missing; `reflect` still answers.
    #[tokio::test]
    async fn no_home_or_no_guid_is_named_by_every_verb_that_needs_it() {
        let h = home();
        let why = "neither FANTASTIC_HOME nor HOME is set";
        let none = UserStore::new(Err(why.into()), h.with_file_name("proj"));
        let (k, id) = fantastic(&none, Some("g-1"), json!({SWITCH: true}));
        for p in [
            json!({"type": "list"}),
            json!({"type": "shutdown"}),
            json!({"type": SWITCH, "value": false}),
            json!({"type": "name_home_folder", "name": "work"}),
            json!({"type": "set_canvas", "url": "http://127.0.0.1:1/x"}),
            json!({"type": "unstore", "guid": "g-2"}),
            json!({"type": "unstore_others"}),
        ] {
            let r = call(&none, &k, &id, p.clone()).await;
            assert_eq!(r["reason"], NOT_FOUND, "{p}: {r}");
            assert_eq!(r["error"], json!(format!("user_store: {why}")), "{p}");
        }
        assert_eq!(meta(&k, &id)[SWITCH], true);
        assert!(!meta(&k, &id).contains_key(NAME));
        let r = call(&none, &k, &id, json!({"type": "reflect"})).await;
        assert_eq!(
            (&r["home"], &r[SWITCH]),
            (&Value::Null, &json!(true)),
            "{r}"
        );

        let s = UserStore::new(Ok(h.clone()), h.with_file_name("proj"));
        let (k, id) = fantastic(&s, None, json!({SWITCH: true}));
        for p in [
            json!({"type": "boot"}),
            json!({"type": "shutdown"}),
            json!({"type": SWITCH, "value": false}),
            json!({"type": "name_home_folder"}),
        ] {
            let r = call(&s, &k, &id, p.clone()).await;
            assert_eq!(r["reason"], NOT_FOUND, "{p}: {r}");
            assert!(r["error"].as_str().unwrap().contains("no guid"), "{p}: {r}");
        }
        assert!(!h.exists(), "nothing was made in the home");
    }

    /// The kernel's own bookkeeping run cannot wait for the record to land: the switch and the
    /// name are refused there, before the record or the home is touched.
    #[tokio::test]
    async fn the_switch_and_the_name_are_refused_in_a_bookkeeping_run() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.with_file_name("proj"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        let me = k.resolve_target(id.as_str()).unwrap();
        let record = meta(&k, &id);
        for p in [
            json!({"type": SWITCH, "value": true}),
            json!({"type": "name_home_folder", "name": "work"}),
        ] {
            let r = fantastic_kernel::test_support::bookkeeping(&k, &me, p.clone()).await;
            assert_eq!(r.result["reason"], BAD_ARG, "{p}: {}", r.result);
        }
        assert_eq!(meta(&k, &id), record);
        assert!(!h.exists());
    }

    /// A folder whose `fantastic.yaml` is missing or is no YAML is nobody's: it is not listed,
    /// not removed with the others, and its name is taken.
    #[tokio::test]
    async fn a_folder_without_a_readable_info_is_nobodys_and_stays() {
        let h = home();
        let (s, k, id) = two_stored(&h).await;
        for name in ["empty", "broken"] {
            crate::private_dirs(&h, &fantastics_dir(&h).join(name)).unwrap();
        }
        let broken = fantastics_dir(&h).join("broken").join(INFO);
        crate::write_private(&broken, b"guid: [g-3\n").unwrap();
        // a file beside the folders is no location either
        crate::write_private(&fantastics_dir(&h).join("notes.txt"), b"mine").unwrap();
        let l = call(&s, &k, &id, json!({"type": "list"})).await;
        let mut listed: Vec<&str> = l["locations"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|l| l["folder"].as_str())
            .collect();
        listed.sort_unstable();
        assert_eq!(listed, ["g-1", "g-2"], "{l}");
        for name in ["empty", "broken"] {
            let p = json!({"type": "name_home_folder", "name": name});
            let r = call(&s, &k, &id, p).await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some(BAD_ARG), Some("name")),
                "{name}: {r}"
            );
        }
        let r = call(&s, &k, &id, json!({"type": "unstore_others"})).await;
        assert_eq!(r, json!({"unstored": ["g-2"]}));
        assert_eq!(folders(&h), vec!["broken", "empty", "g-1", "notes.txt"]);
    }

    // ─── the web side: its renderer ─────────────────

    #[test]
    fn renderer_is_declared() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("p"));
        let src = Handler::renderer(&s, &Map::new()).expect("a renderer");
        assert!(src.contains("export function mount(ctx)"), "{src}");
        assert!(src.contains("agent.call("), "it calls its own verbs: {src}");
    }

    #[tokio::test]
    async fn reflect_has_no_view() {
        let h = home();
        let s = UserStore::new(Ok(h.clone()), h.parent().unwrap().join("p"));
        let (k, id) = fantastic(&s, Some("g-1"), json!({}));
        let r = call(&s, &k, &id, json!({"type": "reflect"})).await;
        assert!(r.get("view").is_none(), "{r}");
    }
}
