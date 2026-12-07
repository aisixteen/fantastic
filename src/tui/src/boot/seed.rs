//! THE ONLY WRITE POINT of a first run: it materialises `blueprint.yaml`.
//!
//! The base tree is DATA, embedded in the binary, applied once at init. Init runs
//! in the LAUNCHER, before the kernel starts (`main.rs`: `starts_kernel(argv)`
//! then `seed_dir_with`). The kernel and `main_with` never seed, and a command
//! that starts no kernel writes nothing. Every later run rehydrates what is on
//! disk and never reads the blueprint again.
//!
//! DISK POSITION IS THE PARENT. The kernel takes a child's parent from the
//! directory it sits in and ignores any `parent_id` field, so the blueprint may
//! not carry one — the writer refuses it rather than write two truths that can
//! disagree.
//!
//! THE TREE AND ITS LINES ARE THESE RECORDS (grant model v9): every `can` line the
//! initial tree holds is written here, and no code writes one later. An embedder's
//! blueprint may add lines to an agent an earlier blueprint wrote (a parent entry's
//! `can`), each checked as the kernel checks a line handed out: the agent's ancestors
//! hold it (see [`add_lines`]).

use serde_json::{Map, Value};

use crate::atomic;
#[cfg(test)]
use crate::env::Paths;

/// The base tree, compiled in so the binary is self-contained.
pub const BLUEPRINT: &str = include_str!("../../blueprint.yaml");

/// How a line in the blueprint names the root. The root's id is the kernel's to
/// choose (it changed once already, `core` → `kernel_state`), so the blueprint
/// never spells it: the writer puts the kernel's own id in its place.
pub const ROOT_PLACEHOLDER: &str = "@root";

/// Rewrite a `@root` target in the record's `can` to the kernel's root id.
fn resolve_root(record: &mut Map<String, Value>) {
    if let Some(Value::Object(can)) = record.get_mut("can") {
        if let Some(v) = can.remove(ROOT_PLACEHOLDER) {
            can.insert(fantastic_kernel::bootstrap::DEFAULT_ROOT_ID.to_string(), v);
        }
    }
}

/// Parse the blueprint into its top-level entries. Every error names what is
/// wrong: a blueprint that does not say what it means must not be applied.
fn entries(text: &str) -> Result<Vec<Value>, String> {
    let doc: Value = serde_yaml::from_str(text).map_err(|e| format!("blueprint: {e}"))?;
    match doc.get("agents") {
        Some(Value::Array(a)) => Ok(a.clone()),
        _ => Err("blueprint: top level must be `agents: [...]`".into()),
    }
}

/// The blueprint's `root:` fields — set on the kernel's own root at boot, each
/// only while the root does not carry it (see `Host::boot`).
pub fn root_fields() -> Result<Map<String, Value>, String> {
    let doc: Value = serde_yaml::from_str(BLUEPRINT).map_err(|e| format!("blueprint: {e}"))?;
    match doc.get("root") {
        Some(Value::Object(m)) => Ok(m.clone()),
        _ => Err("blueprint: `root:` must be a map of the root's fields".into()),
    }
}

/// Every id written so far, with where it sits on disk and which blueprint wrote
/// it. Ids are one namespace across the whole tree, so a second writer of an id
/// (other than as a parent entry, see [`write_blueprint`]) is a clash.
#[derive(Default)]
struct Written {
    ids: std::collections::HashMap<String, (std::path::PathBuf, String)>,
}

impl Written {
    fn claim(&mut self, id: &str, here: &std::path::Path, who: &str) -> Result<(), String> {
        match self.ids.get(id) {
            Some((_, first)) => Err(format!(
                "blueprint: `{id}` in {who} is already written by {first}"
            )),
            None => {
                self.ids.insert(id.to_string(), (here.to_path_buf(), who.to_string()));
                Ok(())
            }
        }
    }
}

/// Write one level of the tree under `dir` (which is some `…/agents`), then
/// recurse into each entry's own `agents:`.
fn write_level(dir: &std::path::Path, list: &[Value], seen: &mut Written, who: &str) -> Result<(), String> {
    for entry in list {
        let obj = entry
            .as_object()
            .ok_or_else(|| format!("blueprint: an entry under {} is not a map", dir.display()))?;
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("blueprint: an entry under {} has no `id`", dir.display()))?;
        if obj.contains_key("parent_id") {
            return Err(format!(
                "blueprint: `{id}` names a parent_id; the directory is the parent"
            ));
        }
        let here = dir.join(id);
        seen.claim(id, &here, who)?;
        std::fs::create_dir_all(&here)
            .map_err(|e| format!("could not write {}: {e}", here.display()))?;

        let mut record: Map<String, Value> = obj.clone();
        let kids = record.remove("agents");
        resolve_root(&mut record);
        atomic::write_yaml(&here.join("agent.yaml"), &Value::Object(record))?;

        match kids {
            None => {}
            Some(Value::Array(k)) => write_level(&here.join("agents"), &k, seen, who)?,
            Some(_) => return Err(format!("blueprint: `{id}.agents` must be a list")),
        }
    }
    Ok(())
}

/// Write one blueprint's top level. A top entry is a PARENT entry when it names
///
/// - an agent an EARLIER blueprint wrote, or
/// - the ROOT (`@root`, or the kernel's own root id).
///
/// It carries `id`, `agents:` (written beneath that agent) and, on an agent (not the
/// root, whose record is the kernel's), `can:`: lines added to that agent's record once
/// the whole blueprint is written ([`add_lines`]). Nothing else.
fn write_blueprint(_cli: &std::path::Path, agents_dir: &std::path::Path, list: &[Value], seen: &mut Written, who: &str) -> Result<(), String> {
    let earlier: std::collections::HashSet<String> = seen.ids.keys().cloned().collect();
    let root_id = fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;
    let mut lines: Vec<(String, Map<String, Value>)> = Vec::new();
    for entry in list {
        let id = entry
            .as_object()
            .and_then(|o| o.get("id"))
            .and_then(Value::as_str)
            .filter(|id| earlier.contains(*id) || *id == ROOT_PLACEHOLDER || *id == root_id);
        let Some(id) = id else {
            write_level(agents_dir, std::slice::from_ref(entry), seen, who)?;
            continue;
        };
        let obj = entry.as_object().expect("an entry with an id is a map");
        let is_root = id == ROOT_PLACEHOLDER || id == root_id;
        let first = seen.ids.get(id).map_or_else(|| "the kernel".to_string(), |(_, f)| f.clone());
        if let Some(extra) = obj.keys().find(|k| !matches!(k.as_str(), "id" | "agents" | "can") || (is_root && k.as_str() == "can")) {
            return Err(format!(
                "blueprint: `{id}` in {who} is already written by {first}; as a parent it may carry only `id`, `agents` and (not on the root) `can`, not `{extra}`"
            ));
        }
        match obj.get("can") {
            None => {}
            Some(Value::Object(can)) => lines.push((id.to_string(), can.clone())),
            Some(_) => return Err(format!("blueprint: `{id}.can` must be a map")),
        }
        let under = if is_root {
            agents_dir.to_path_buf()
        } else if let Some((at, _)) = seen.ids.get(id) {
            at.join("agents")
        } else {
            continue;
        };
        match obj.get("agents") {
            None => {}
            Some(Value::Array(k)) => write_level(&under, k, seen, who)?,
            Some(_) => return Err(format!("blueprint: `{id}.agents` must be a list")),
        }
    }
    add_lines(agents_dir, &lines, seen, who)
}

/// The ids from the top of the tree down to the agent at `at` (itself last): disk position
/// is the parent, so the chain is the `…/agents/<id>` steps of its path.
fn chain(agents_dir: &std::path::Path, at: &std::path::Path) -> Vec<String> {
    at.strip_prefix(agents_dir)
        .map(|rel| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .filter(|c| c != "agents")
                .collect()
        })
        .unwrap_or_default()
}

fn record_at(at: &std::path::Path) -> Result<Map<String, Value>, String> {
    match atomic::read_yaml(&at.join("agent.yaml"))? {
        Value::Object(m) => Ok(m),
        _ => Err(format!("blueprint: {} is not a record", at.display())),
    }
}

/// Does `held` (a record's line) cover `want` (one key of a line: `call` verbs, or another
/// level)? `call` verbs are covered verb by verb by a `call` holding them or `*`, and by any
/// `update` (an update line calls every verb); another level only by the same level, the
/// same value.
fn covers(held: &Value, key: &str, want: &Value) -> bool {
    if key == "call" {
        let has = |v: &Value| {
            held.get("call")
                .and_then(Value::as_array)
                .is_some_and(|a| a.contains(v) || a.contains(&Value::from("*")))
        };
        return held.get("update").is_some()
            || want.as_array().is_some_and(|w| w.iter().all(has));
    }
    held.get(key) == Some(want)
}

/// Add each parent entry's `can` to that agent's record, after the whole blueprint is
/// written (a line may name an agent the same blueprint writes further down).
///
/// A line on a target the record holds no line on is written as given; on a target it
/// holds one on, the levels are merged: `call` verbs join, another level is added when
/// the record holds none of it and must be the same when it does.
///
/// Each line is checked as the kernel checks a line handed out (ancestor cap): every
/// ancestor of the agent whose tree does not hold the target holds the line too, on the
/// target or on one of its ancestors. The root holds every line.
fn add_lines(agents_dir: &std::path::Path, lines: &[(String, Map<String, Value>)], seen: &Written, who: &str) -> Result<(), String> {
    let root_id = fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;
    let at = |id: &str| seen.ids.get(id).map(|(p, _)| p.clone());
    // merge first: a line may be held by an ancestor's line this same blueprint adds
    let mut added: Vec<(String, String, Map<String, Value>)> = Vec::new();
    for (id, can) in lines {
        let here = at(id).ok_or_else(|| format!("blueprint: `{id}` is not written"))?;
        let mut rec = record_at(&here)?;
        let held = rec
            .entry("can")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| format!("blueprint: `{id}.can` is not a map"))?;
        for (target, line) in can {
            let target = if target == ROOT_PLACEHOLDER { root_id.to_string() } else { target.clone() };
            let line = line
                .as_object()
                .ok_or_else(|| format!("blueprint: `{id}.can.{target}` in {who} must be a map"))?;
            let slot = held
                .entry(target.clone())
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or_else(|| format!("blueprint: `{id}.can.{target}` is not a map"))?;
            for (key, want) in line {
                match (key.as_str(), slot.get_mut(key)) {
                    ("call", Some(Value::Array(verbs))) => {
                        for v in want.as_array().into_iter().flatten() {
                            if !verbs.contains(v) {
                                verbs.push(v.clone());
                            }
                        }
                    }
                    (_, None) => {
                        slot.insert(key.clone(), want.clone());
                    }
                    (_, Some(have)) if have == want => {}
                    (_, Some(have)) => {
                        return Err(format!(
                            "blueprint: `{id}` holds `{key}: {have}` on `{target}`; {who} adds `{want}`, which does not merge into it"
                        ))
                    }
                }
            }
            added.push((id.clone(), target, line.clone()));
        }
        atomic::write_yaml(&here.join("agent.yaml"), &Value::Object(rec))?;
    }
    for (id, target, line) in &added {
        let holder = chain(agents_dir, &at(id).unwrap_or_default());
        let target_chain = if target == root_id {
            Vec::new()
        } else {
            chain(agents_dir, &at(target).ok_or_else(|| {
                format!("blueprint: {who} gives `{id}` a line on `{target}`, which is not written")
            })?)
        };
        // the ancestors of the holder, nearest first; the root (above the top) holds all
        for a in holder.iter().rev().skip(1) {
            if target_chain.contains(a) {
                break; // its tree holds the target, and so does every tree above it
            }
            let a_can = record_at(&at(a).unwrap_or_default())?
                .get("can")
                .cloned()
                .unwrap_or(Value::Null);
            let reach = target_chain.iter().map(String::as_str).chain(std::iter::once(target.as_str()));
            let held_by = |key: &str, want: &Value| {
                reach.clone().any(|t| a_can.get(t).is_some_and(|h| covers(h, key, want)))
            };
            if let Some((key, want)) = line.iter().find(|(k, w)| !held_by(k, w)) {
                return Err(format!(
                    "blueprint: {who} gives `{id}` `{key}: {want}` on `{target}`, which its ancestor `{a}` does not hold"
                ));
            }
        }
    }
    Ok(())
}

/// Init: write every record the blueprint names.
///
/// A partial tree is left in place on failure, and the error says so: silently
/// removing a directory the user may have had other files in would be worse than
/// a clear message.
#[cfg(test)]
pub fn write_all(paths: &Paths) -> Result<(), String> {
    write_from(&paths.store, &[BLUEPRINT])
}

/// THE HOST ENTRY POINT: seed the state folder `state` the way the `fantastic` CLI does on a first
/// run. A launcher (fantastic's own, or an embedder's) calls this before `main_with` when `starts_kernel(argv)`.
///
/// Idempotent: when `state` already exists it writes nothing and
/// returns `Ok(false)`; otherwise it writes the blueprint tree (the `user`
/// record and its children) and returns `Ok(true)`. Refuses the fantastic home
/// itself, like the CLI. The error text is the writer's.
pub fn seed_dir(state: &std::path::Path) -> Result<bool, String> {
    seed_dir_with(state, &[])
}

/// [`seed_dir`] plus an embedder's own blueprints, written after the stock one,
/// in order, by the same writer and under the same rules (no `parent_id`,
/// `@root` resolved, disk position is the parent). Ids land as written.
///
/// A top entry whose id an earlier blueprint wrote (or the root, `@root`) is a
/// parent entry: `id` and `agents:` (written beneath that agent). Lines live in
/// each agent's own record, so a parent entry adds none. Any other field on a
/// parent entry is refused, and so is any other reuse of an earlier id, naming
/// both writers. On a refusal the tree
/// written so far stays on disk.
pub fn seed_dir_with(state: &std::path::Path, blueprints: &[&str]) -> Result<bool, String> {
    if state.exists() {
        return Ok(false);
    }
    fantastic_kernel::bootstrap::refuse_home_as_state_dir(state, fantastic_kernel::bootstrap::fantastic_home().as_deref())
        .map_err(|e| e.to_string())?;
    let mut texts = vec![BLUEPRINT];
    texts.extend_from_slice(blueprints);
    write_from(state, &texts)?;
    Ok(true)
}

/// `write_all` over explicit blueprint texts (the first is the stock one), so
/// tests can prove the writer's refusals without editing the shipped file.
fn write_from(state: &std::path::Path, texts: &[&str]) -> Result<(), String> {
    // Parse every blueprint before the first write: a text that does not parse
    // must not leave a half-seeded store behind.
    let lists = texts.iter().map(|t| entries(t)).collect::<Result<Vec<_>, _>>()?;
    let cli = state.join("cli");
    std::fs::create_dir_all(&cli).map_err(|e| format!("could not write {}: {e}", cli.display()))?;

    // NOT WRITTEN HERE: `.fantastic/agent.yaml`. The kernel creates the root
    // itself on first boot, with its own id and a freshly minted guid. Writing it
    // from here would be this shell guessing at a record the kernel owns.
    let agents = state.join("agents");
    let mut seen = Written::default();
    for (i, list) in lists.iter().enumerate() {
        let who = if i == 0 { "the stock blueprint".to_string() } else { format!("blueprint {i}") };
        write_blueprint(&cli, &agents, list, &mut seen, &who)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The root's id, as the kernel names it — never spelled in the tui.
    const ROOT_ID: &str = fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;
    /// The one level-one node the blueprint writes: everything is under it.
    const USER: &str = "user";

    fn sandbox(tag: &str) -> Paths {
        let d = std::env::temp_dir().join(format!("fc-seed-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Paths::of(d.join(".fantastic"), d)
    }

    fn rec(p: &Paths, rel: &str) -> Value {
        let f = p.store.join("agents").join(rel);
        crate::atomic::read_yaml(&f).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn the_tree_on_disk_is_the_specified_tree() {
        let p = sandbox("tree");
        assert!(!p.store.exists());
        write_all(&p).unwrap();

        // Level one: exactly these nodes.
        let mut lvl1: Vec<String> = std::fs::read_dir(p.store.join("agents"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        lvl1.sort();
        assert_eq!(lvl1, vec!["kernel_memory", "sidebar", USER]);

        // Under `user`: exactly these, NESTED under it, which is what makes them
        // its children — the kernel reads the parent off the directory.
        let mut inset: Vec<String> = std::fs::read_dir(p.store.join("agents/user/agents"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        inset.sort();
        assert_eq!(
            inset,
            vec!["canvas_root", "credentials", "exec", "files", "home", "memory", "store", "web"]
        );

        assert!(
            p.store.exists(),
            "the directory is seeded, so the next run rehydrates"
        );
        assert!(p.cli.is_dir());
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn the_root_names_the_blueprints_memory_store() {
        let f = root_fields().unwrap();
        // the KERNEL'S store is RAM; the AI store is the sqlite file
        assert_eq!(f["memory_store_id"], json!("kernel_memory"));
        let list = entries(BLUEPRINT).unwrap();
        let km = list.iter().find(|e| e["id"] == json!("kernel_memory")).expect("the kernel's store is a root child");
        assert_eq!(km["handler_module"], json!(fantastic_ram_store::HANDLER_MODULE));
        let kids = list.iter().find(|e| e["id"] == json!(USER)).and_then(|u| u["agents"].as_array()).expect("user holds the tree");
        let mem = kids.iter().find(|e| e["id"] == json!("memory")).expect("the store is in the blueprint");
        assert_eq!(mem["handler_module"], json!(fantastic_sqlite_store::HANDLER_MODULE));
        assert!(mem.get("operator").is_none(), "the kernel no longer writes the AI store");
        assert_eq!(mem["admins"], json!(["kernel"]));
    }

    /// Every record the writer put on disk: `id → (parent id, can)`, the parent read off
    /// the directory it sits in (`None` for a level-one record: the kernel's root).
    fn tree(p: &Paths) -> std::collections::BTreeMap<String, (Option<String>, Value)> {
        fn walk(
            dir: &std::path::Path,
            parent: Option<&str>,
            out: &mut std::collections::BTreeMap<String, (Option<String>, Value)>,
        ) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.filter_map(Result::ok) {
                let id = e.file_name().to_string_lossy().into_owned();
                let r = crate::atomic::read_yaml(&e.path().join("agent.yaml")).unwrap_or_else(|e| panic!("{e}"));
                out.insert(id.clone(), (parent.map(str::to_string), r.get("can").cloned().unwrap_or(Value::Null)));
                walk(&e.path().join("agents"), Some(&id), out);
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(&p.store.join("agents"), None, &mut out);
        out
    }

    /// The line the page's leg holds on what it draws: `web_call`, `reflect` and `watch`.
    fn page_call() -> Value {
        json!({"call": ["web_call", "reflect", "watch"]})
    }

    #[test]
    fn the_seeded_tree_and_its_lines_are_the_initial_tree() {
        let p = sandbox("initial");
        write_all(&p).unwrap();
        let star = json!({"create": {"who": ["*"], "what": "*"}});
        let none = Value::Null;
        let expect: Vec<(&str, Option<&str>, Value)> = vec![
            ("kernel_memory", None, none.clone()),
            ("sidebar", None, json!({"files": {"call": ["reflect"]}, ROOT_ID: {"call": ["reflect"]}})),
            ("kernels", Some("sidebar"), none.clone()),
            ("agents", Some("sidebar"), json!({"files": {"call": ["reflect"]}, ROOT_ID: {"call": ["reflect"]}})),
            (
                USER,
                None,
                json!({"credentials": {"call": ["get"]}, ROOT_ID: {"call": ["reflect"]}, "sidebar": page_call(), "kernels": page_call(), "agents": page_call()}),
            ),
            ("store", Some(USER), none.clone()),
            ("prompt_file", Some("store"), json!({"$parent": {"call": ["read", "watch_path", "unwatch_path"]}})),
            ("memory", Some(USER), none.clone()),
            ("credentials", Some(USER), none.clone()),
            ("files", Some(USER), none.clone()),
            ("static_files", Some("files"), json!({"$parent": {"call": ["list", "read_stream", "watch_path", "unwatch_path"]}})),
            ("exec", Some(USER), none.clone()),
            ("home", Some(USER), none.clone()),
            (
                "web",
                Some(USER),
                json!({
                    "canvas_root": star.clone(),
                    "static_files": {"call": ["read", "list", "read_stream"]},
                    "user": {"call": ["web_call", "reflect", "watch"]},
                    "sidebar": page_call(),
                    "kernels": page_call(),
                    "agents": page_call(),
                }),
            ),
            // every page socket runs as this leg: web_call, reflect and watch on the canvas_root subtree
            ("canvas_ws", Some("web"), json!({"canvas_root": page_call(), "sidebar": page_call(), "kernels": page_call(), "agents": page_call()})),
            ("canvas_page", Some("web"), json!({"static_files": {"call": ["read", "list"]}})),
            (
                "mcp",
                Some("web"),
                json!({
                    "canvas_root": star.clone(),
                }),
            ),
            ("mcp_config", Some("mcp"), none.clone()),
            (
                "canvas_root",
                Some(USER),
                json!({
                    "canvas_root": star.clone(),
                    "memory": {"call": ["append", "read", "copy", "search", "put_bytes", "get_bytes"]},
                    "prompt_file": {"call": ["read", "watch"]},
                    "credentials": {"call": ["get"]},
                    "user": {"call": ["inquiry", "inquiries", "answer_inquiry"]},
                    "home": {"call": ["load_tree"]},
                    "files": {"call": ["list", "read", "watch_path", "unwatch_path", "watch"]},
                    ROOT_ID: {"call": ["reflect"]},
                }),
            ),
            (
                "canvas_garage",
                Some("canvas_root"),
                json!({
                    "credentials": {"call": ["get"]},
                    "memory": {"call": ["append", "read", "copy", "search"]},
                    "canvas_garage": {"create": {"who": ["*"], "what": {
                        "ai_chat.tools": {"model": "*"},
                        "exec_bridge.tools": {"allowed": "*"},
                        "file_bridge.tools": {"root": "*"},
                        "anthropic_backend.tools": {"can": {"credentials": {"call": ["get"]}}, "endpoint": "*", "model": "*"},
                    }}},
                }),
            ),
        ];
        let want: std::collections::BTreeMap<String, (Option<String>, Value)> = expect
            .into_iter()
            .map(|(id, parent, can)| (id.to_string(), (parent.map(str::to_string), can)))
            .collect();
        assert_eq!(tree(&p), want);
        let _ = std::fs::remove_dir_all(&p.work);
    }

    /// The `agent.yaml` of `id`, wherever it sits.
    fn walk_to(p: &Paths, id: &str) -> std::path::PathBuf {
        fn find(dir: &std::path::Path, id: &str) -> Option<std::path::PathBuf> {
            for e in std::fs::read_dir(dir).ok()?.filter_map(Result::ok) {
                if e.file_name().to_string_lossy() == id {
                    return Some(e.path().join("agent.yaml"));
                }
                if let Some(f) = find(&e.path().join("agents"), id) {
                    return Some(f);
                }
            }
            None
        }
        find(&p.store.join("agents"), id).unwrap_or_else(|| panic!("{id} is on disk"))
    }

    #[test]
    fn the_root_record_is_left_to_the_kernel() {
        let p = sandbox("root");
        write_all(&p).unwrap();
        assert!(
            !p.store.join("agent.yaml").exists(),
            "the kernel creates its own root, with its own guid"
        );
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn no_record_carries_a_parent_id_because_the_directory_is_the_parent() {
        let p = sandbox("noparent");
        write_all(&p).unwrap();
        for (id, _) in tree(&p) {
            let r = crate::atomic::read_yaml(&walk_to(&p, &id)).unwrap();
            assert!(r.get("parent_id").is_none(), "{id} names a parent twice");
        }
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn exec_can_run_anything() {
        let p = sandbox("exec");
        write_all(&p).unwrap();
        let e = rec(&p, "user/agents/exec/agent.yaml");
        // A leg with no `allowed` runs nothing; who may call it is the callers' lines.
        assert_eq!(e["allowed"], json!([".*"]));
        assert!(e.get("can").is_none(), "exec holds no lines");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn files_exposes_the_project_folder() {
        let p = sandbox("files");
        write_all(&p).unwrap();
        let f = rec(&p, "user/agents/files/agent.yaml");
        assert_eq!(f["root"], ".");
        // the whole project root: the file views over it read, list and watch it
        assert_eq!(f["allow"], serde_json::json!(["."]));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn the_human_holds_only_the_cap_chain_lines() {
        let p = sandbox("grants");
        write_all(&p).unwrap();
        let u = rec(&p, "user/agent.yaml");
        // the key line
        assert_eq!(
            u["can"],
            json!({"credentials": {"call": ["get"]}, ROOT_ID: {"call": ["reflect"]}, "sidebar": page_call(), "kernels": page_call(), "agents": page_call()})
        );
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn init_writes_no_roster_file() {
        let p = sandbox("noroster");
        write_all(&p).unwrap();
        assert!(!p.store.join("kernel.yaml").exists(), "every agent is a record under agents/");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn a_blueprint_naming_a_parent_is_refused() {
        let p = sandbox("parent");
        let err = write_from(&p.store, &["agents:\n  - id: x\n    parent_id: core\n"]).unwrap_err();
        assert!(err.contains("parent_id"), "{err}");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn the_store_is_a_file_bridge_over_the_store_dir() {
        // Without it the kernel keeps the ledger and messages in RAM.
        let p = sandbox("store");
        write_all(&p).unwrap();
        let s = rec(&p, "user/agents/store/agent.yaml");
        assert_eq!(s["handler_module"], "file_bridge.tools");
        assert_eq!(
            s["allow"],
            json!(["."]),
            "a bridge is deny-all per path: the store exposes its whole dir"
        );
        assert_eq!(s["root"], "@state");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn a_root_line_is_written_as_the_kernels_own_root_id() {
        let p = sandbox("root_id");
        write_from(&p.store, &["agents:\n  - id: x\n    handler_module: ram_store.tools\n    can:\n      '@root': {call: [reflect]}\n"])
            .unwrap();
        let x = rec(&p, "x/agent.yaml");
        assert!(x["can"].get(ROOT_PLACEHOLDER).is_none(), "the placeholder never reaches disk");
        assert_eq!(x["can"][ROOT_ID], json!({"call": ["reflect"]}));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    fn snapshot(root: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(base: &std::path::Path, d: &std::path::Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for e in std::fs::read_dir(d).unwrap().filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else {
                    // `/`-joined whatever the OS: the keys are compared with `agents/<id>/agent.yaml`
                    let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                    out.insert(rel, std::fs::read(&p).unwrap());
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    #[test]
    fn seed_dir_on_a_fresh_dir_writes_the_same_tree_as_the_cli() {
        let a = sandbox("seed_a");
        let b = sandbox("seed_b");
        assert_eq!(seed_dir(&a.store), Ok(true));
        write_all(&b).unwrap();
        let (sa, sb) = (snapshot(&a.store), snapshot(&b.store));
        assert_eq!(sa, sb);
        for k in ["kernel_memory", "user", "user/agents/memory", "user/agents/store", "user/agents/exec", "user/agents/files", "user/agents/web", "user/agents/canvas_root"] {
            assert!(sa.contains_key(&format!("agents/{k}/agent.yaml")), "{k}");
        }
        assert!(!sa.contains_key("agent.yaml"), "the kernel owns the root record");
        let _ = std::fs::remove_dir_all(&a.work);
        let _ = std::fs::remove_dir_all(&b.work);
    }

    #[test]
    fn seed_dir_twice_changes_nothing() {
        let p = sandbox("seed_twice");
        assert_eq!(seed_dir(&p.store), Ok(true));
        let f = p.store.join("agents/user/agent.yaml");
        let mut text = std::fs::read_to_string(&f).unwrap();
        text.push_str("# marker\n");
        std::fs::write(&f, &text).unwrap();
        let before = snapshot(&p.store);
        assert_eq!(seed_dir(&p.store), Ok(false));
        assert_eq!(snapshot(&p.store), before);
        assert!(std::fs::read_to_string(&f).unwrap().contains("# marker"));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn seed_dir_leaves_an_existing_store_alone() {
        let p = sandbox("seed_existing");
        std::fs::create_dir_all(&p.store).unwrap();
        assert_eq!(seed_dir(&p.store), Ok(false));
        assert!(!p.store.join("agents").exists());
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn seed_dir_reports_a_write_failure() {
        let p = sandbox("seed_fail");
        let file = p.work.join("not_a_dir");
        std::fs::write(&file, b"x").unwrap();
        let err = seed_dir(&file.join(".fantastic")).unwrap_err();
        assert!(err.contains("could not write"), "{err}");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    fn seed_with(tag: &str, bp: &str) -> (Paths, Result<bool, String>) {
        let p = sandbox(tag);
        let r = seed_dir_with(&p.store, &[bp]);
        (p, r)
    }

    #[test]
    fn an_embedder_entry_is_written_with_its_id_and_the_stock_tree_too() {
        let (p, r) = seed_with("emb_top", "agents:\n  - id: probe\n    handler_module: ram_store.tools\n");
        assert_eq!(r, Ok(true));
        assert_eq!(rec(&p, "probe/agent.yaml")["id"], "probe");
        assert!(p.store.join("agents/user/agent.yaml").is_file());
        assert!(p.store.join("agents/user/agents/memory/agent.yaml").is_file());
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn a_parent_entry_places_children_under_a_stock_agent_and_leaves_its_record() {
        let plain = sandbox("emb_plain");
        write_all(&plain).unwrap();
        let (p, r) = seed_with(
            "emb_parent",
            "agents:\n  - id: user\n    agents:\n      - id: probe2\n        handler_module: ram_store.tools\n        can:\n          '@root': {call: ['*']}\n",
        );
        assert_eq!(r, Ok(true));
        let kid = rec(&p, "user/agents/probe2/agent.yaml");
        assert_eq!(kid["id"], "probe2");
        assert!(kid["can"].get(ROOT_PLACEHOLDER).is_none());
        assert_eq!(kid["can"][ROOT_ID], json!({"call": ["*"]}));
        assert_eq!(rec(&p, "user/agent.yaml"), rec(&plain, "user/agent.yaml"));
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    #[test]
    fn a_parent_entry_carries_only_id_and_agents() {
        let (p, r) = seed_with(
            "emb_root",
            "agents:\n  - id: '@root'\n    agents:\n      - id: probe\n        handler_module: ram_store.tools\n",
        );
        assert_eq!(r, Ok(true));
        assert_eq!(rec(&p, "probe/agent.yaml")["id"], "probe");
        assert!(!p.store.join("agent.yaml").exists(), "the root record stays the kernel's");
        let _ = std::fs::remove_dir_all(&p.work);
        // the root's record is the kernel's: no line is added to it
        let (p, r) = seed_with("emb_root_can", "agents:\n  - id: '@root'\n    can:\n      user: {call: [reflect]}\n");
        assert!(r.unwrap_err().contains("`can`"));
        let _ = std::fs::remove_dir_all(&p.work);
        // a line on an agent no blueprint writes
        let (p, r) = seed_with("emb_line", "agents:\n  - id: user\n    can:\n      probe: {call: [ping]}\n");
        assert!(r.unwrap_err().contains("probe"));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    /// The page leg of an embedder: its blueprint writes an agent under `user` and gives the
    /// stock `canvas_ws` a line on it (the stock `web` above it holds the line, on `user`).
    #[test]
    fn a_parent_entry_adds_the_lines_its_ancestors_hold_to_a_stock_record() {
        let plain = sandbox("emb_can_plain");
        write_all(&plain).unwrap();
        let bp = "agents:\n  - id: user\n    agents:\n      - id: probe\n        handler_module: ram_store.tools\n  - id: canvas_ws\n    can:\n      probe: {call: [reflect, watch]}\n      sidebar: {call: [web_call, list]}\n      '@root': {call: [reflect]}\n";
        let (p, r) = seed_with("emb_can", "agents:\n  - id: user\n    agents:\n      - id: probe\n        handler_module: ram_store.tools\n  - id: canvas_ws\n    can:\n      probe: {call: [reflect, watch]}\n");
        assert_eq!(r, Ok(true));
        let ws = "user/agents/web/agents/canvas_ws/agent.yaml";
        let mut want = rec(&plain, ws);
        want["can"]["probe"] = json!({"call": ["reflect", "watch"]});
        assert_eq!(rec(&p, ws), want, "the line is added; every other field and line stays");
        let _ = std::fs::remove_dir_all(&p.work);
        // `list` on the sidebar: the stock `web` holds no such verb there, so the leg may not
        let (p, r) = seed_with("emb_can_cap", bp);
        let err = r.unwrap_err();
        assert!(err.contains("canvas_ws") && err.contains("sidebar") && err.contains("`web`"), "{err}");
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    #[test]
    fn a_parent_entrys_line_merges_into_the_line_the_record_holds() {
        let plain = sandbox("emb_merge_plain");
        write_all(&plain).unwrap();
        let ws = "user/agents/web/agents/canvas_ws/agent.yaml";
        let held = rec(&plain, ws)["can"]["sidebar"]["call"].as_array().unwrap().clone();
        // `reflect` is held already, `web_call` too: nothing new, and nothing doubled
        let (p, r) = seed_with("emb_merge", "agents:\n  - id: canvas_ws\n    can:\n      sidebar: {call: [reflect, web_call]}\n");
        assert_eq!(r, Ok(true));
        assert_eq!(rec(&p, ws)["can"]["sidebar"]["call"], Value::Array(held));
        let _ = std::fs::remove_dir_all(&p.work);
        // a call line beside a held one: another level is added beside it
        let p = sandbox("emb_merge_create");
        let first = "agents:\n  - id: user\n    agents:\n      - id: probe\n        handler_module: ram_store.tools\n        can:\n          probe: {call: [send]}\n";
        let second = "agents:\n  - id: probe\n    can:\n      probe: {create: {who: ['*'], what: '*'}}\n";
        assert_eq!(seed_dir_with(&p.store, &[first, second]), Ok(true));
        assert_eq!(rec(&p, "user/agents/probe/agent.yaml")["can"]["probe"], json!({"call": ["send"], "create": {"who": ["*"], "what": "*"}}));
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    #[test]
    fn a_parent_entry_with_another_field_is_refused() {
        let (p, r) = seed_with("emb_field", "agents:\n  - id: user\n    handler_module: x\n");
        let err = r.unwrap_err();
        assert!(err.contains("user") && err.contains("handler_module"), "{err}");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn an_id_clash_with_the_stock_tree_is_refused_naming_both() {
        let (p, r) = seed_with("emb_clash", "agents:\n  - id: probe\n    agents:\n      - id: memory\n");
        let err = r.unwrap_err();
        assert!(err.contains("memory") && err.contains("blueprint 1") && err.contains("stock"), "{err}");
        let (p2, r2) = seed_with("emb_clash_top", "agents:\n  - id: exec\n    handler_module: x\n");
        // `exec` is stock but nested, so a top entry naming it is a parent entry
        // carrying another field: refused too.
        assert!(r2.is_err());
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&p2.work);
    }

    #[test]
    fn a_second_embedder_blueprint_clashing_with_the_first_is_refused() {
        let p = sandbox("emb_two");
        let a = "agents:\n  - id: probe\n";
        let b = "agents:\n  - id: other\n    agents:\n      - id: probe\n";
        let err = seed_dir_with(&p.store, &[a, b]).unwrap_err();
        assert!(err.contains("probe") && err.contains("blueprint 1") && err.contains("blueprint 2"), "{err}");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn seed_dir_with_twice_changes_nothing() {
        let p = sandbox("emb_twice");
        let bp = "agents:\n  - id: probe\n";
        assert_eq!(seed_dir_with(&p.store, &[bp]), Ok(true));
        let before = snapshot(&p.store);
        assert_eq!(seed_dir_with(&p.store, &[bp]), Ok(false));
        assert_eq!(snapshot(&p.store), before);
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn an_embedder_blueprint_naming_parent_id_is_refused() {
        let (p, r) = seed_with("emb_pid", "agents:\n  - id: x\n    parent_id: core\n");
        assert!(r.unwrap_err().contains("parent_id"));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn an_unparsable_embedder_blueprint_writes_nothing() {
        let (p, r) = seed_with("emb_bad", "not: agents\n");
        assert!(r.is_err());
        assert!(!p.store.exists());
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn seed_dir_is_seed_dir_with_nothing() {
        let a = sandbox("emb_eq_a");
        let b = sandbox("emb_eq_b");
        assert_eq!(seed_dir(&a.store), Ok(true));
        assert_eq!(seed_dir_with(&b.store, &[]), Ok(true));
        assert_eq!(snapshot(&a.store), snapshot(&b.store));
        let _ = std::fs::remove_dir_all(&a.work);
        let _ = std::fs::remove_dir_all(&b.work);
    }
}
