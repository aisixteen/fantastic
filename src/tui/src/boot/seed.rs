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
//! THE BLUEPRINT'S ORDER IS THE CHILDREN'S ORDER: each level is listed in the kernel's
//! order file (`children.yaml`) as the blueprint lists it, so a boot walks the tree in that
//! order, and a later create goes last.
//!
//! THE TREE AND ITS LINES ARE THESE RECORDS (grant model v9): every `can` line the
//! initial tree holds is written here, and no code writes one later. An embedder's
//! blueprint may add lines to the agents an earlier blueprint wrote, selected by bundle
//! (a `bundle:` entry's `can`, see [`write_blueprint`]), each checked as the kernel checks
//! a line handed out: the agent's ancestors hold it (see [`add_lines`]).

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

/// The stock AI chat, the one stock agent a product may bring itself: a blueprint with an agent
/// of this id is written without the stock one.
const STOCK_CHAT: &str = "lead";

/// Whether an entry of `list`, or one beneath it, writes the agent `id`.
fn writes(list: &[Value], id: &str) -> bool {
    list.iter()
        .any(|e| e["id"] == id || e["agents"].as_array().is_some_and(|kids| writes(kids, id)))
}

/// `list` without the agent `id`, wherever it stands.
fn without(list: &mut Vec<Value>, id: &str) {
    list.retain(|e| e["id"] != id);
    for e in list {
        if let Some(Value::Array(kids)) = e.get_mut("agents") {
            without(kids, id);
        }
    }
}

/// Rewrite a `@root` target in the record's `can` to the kernel's root id, and in the lines its
/// `create` lines force on what it makes.
fn resolve_root(record: &mut Map<String, Value>) {
    if let Some(Value::Object(can)) = record.get_mut("can") {
        if let Some(v) = can.remove(ROOT_PLACEHOLDER) {
            can.insert(fantastic_kernel::bootstrap::DEFAULT_ROOT_ID.to_string(), v);
        }
        for line in can.values_mut() {
            let what = line.pointer_mut("/create/what");
            let made = what.and_then(Value::as_object_mut);
            for fields in made.into_iter().flat_map(|w| w.values_mut()) {
                if let Some(fields) = fields.as_object_mut() {
                    resolve_root(fields);
                }
            }
        }
    }
}

/// Parse the blueprint into its top-level entries. Every error names what is
/// wrong: a blueprint that does not say what it means must not be applied.
fn entries(text: &str) -> Result<Vec<Value>, String> {
    let doc: Value = serde_yaml::from_str(text)
        .map_err(|e| crate::text("seed.yaml", &[("why", &e.to_string())]))?;
    match doc.get("agents") {
        Some(Value::Array(a)) => Ok(a.clone()),
        _ => Err(crate::text("seed.no_agents", &[])),
    }
}

/// The blueprint's `root:` fields — set on the kernel's own root at boot, each
/// only while the root does not carry it (see `kern::host::boot`).
pub fn root_fields() -> Result<Map<String, Value>, String> {
    let doc: Value = serde_yaml::from_str(BLUEPRINT)
        .map_err(|e| crate::text("seed.yaml", &[("why", &e.to_string())]))?;
    match doc.get("root") {
        Some(Value::Object(m)) => Ok(m.clone()),
        _ => Err(crate::text("seed.root", &[])),
    }
}

/// Where the seeder keeps a product blueprint's `root:` fields: the kernel writes the root's
/// own record, so they wait in the state folder until the first boot sets them.
pub const PRODUCT_ROOT_FIELDS: &str = "root_fields.yaml";

/// The root fields boot sets on the kernel's root of the state folder `state`: the stock
/// blueprint's, then the ones a product blueprint gave when it seeded `state`
/// ([`PRODUCT_ROOT_FIELDS`]).
///
/// # Errors
/// A blueprint or that file that does not parse.
pub fn root_fields_of(state: &std::path::Path) -> Result<Map<String, Value>, String> {
    let mut fields = root_fields()?;
    let file = state.join(PRODUCT_ROOT_FIELDS);
    // none written is none given; a file that cannot be read stops the boot (a field like
    // `position_creates` must not be dropped silently)
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(fields),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let more: Map<String, Value> =
        serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    fields.extend(more);
    Ok(fields)
}

/// A product blueprint's `root:` fields (none when it has no `root:`): never one the stock
/// blueprint sets, which is the shell's.
fn product_root(text: &str, who: &str) -> Result<Map<String, Value>, String> {
    let doc: Value = serde_yaml::from_str(text)
        .map_err(|e| crate::text("seed.yaml", &[("why", &e.to_string())]))?;
    let stock = root_fields()?;
    match doc.get("root") {
        None => Ok(Map::new()),
        Some(Value::Object(m)) => match m.keys().find(|k| stock.contains_key(*k)) {
            Some(k) => Err(crate::text("seed.root_field", &[("k", k), ("who", who)])),
            None => Ok(m.clone()),
        },
        Some(_) => Err(crate::text("seed.root_in", &[("who", who)])),
    }
}

/// Every id written so far, with where it sits on disk and which blueprint wrote
/// it. Ids are one namespace across the whole tree, so a second writer of an id is a
/// clash.
#[derive(Default)]
struct Written {
    ids: std::collections::HashMap<String, (std::path::PathBuf, String)>,
    /// Each written agent's `handler_module`, by id: what a later blueprint's `bundle:`
    /// entry selects ([`write_blueprint`]).
    bundles: std::collections::BTreeMap<String, String>,
}

/// A string value as written (a non-string as its JSON), for an error text.
fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

/// The refusal of an entry naming both `id` and `bundle`: it writes one agent by its id, or
/// patches every agent of a bundle, never both.
fn id_and_bundle(id: &Value, bundle: &Value, who: &str) -> String {
    crate::text(
        "seed.id_and_bundle",
        &[("who", who), ("id", &plain(id)), ("bundle", &plain(bundle))],
    )
}

impl Written {
    fn claim(&mut self, id: &str, here: &std::path::Path, who: &str) -> Result<(), String> {
        match self.ids.get(id) {
            Some((_, first)) => Err(crate::text(
                "seed.written",
                &[("id", id), ("who", who), ("first", first)],
            )),
            None => {
                self.ids
                    .insert(id.to_string(), (here.to_path_buf(), who.to_string()));
                Ok(())
            }
        }
    }
}

/// THE BLUEPRINT'S ORDER: `id` put last in the order file of the agent whose children
/// dir is `dir` (the kernel's `children.yaml`, beside that agent's `agent.yaml`), so the
/// kernel walks the tree in the order the blueprint lists it, as it walks one made by
/// creates.
fn place_last(dir: &std::path::Path, id: &str) -> Result<(), String> {
    let owner = dir
        .parent()
        .ok_or_else(|| crate::text("seed.no_parent", &[("dir", &dir.display().to_string())]))?;
    let file = owner.join(fantastic_kernel::persistence::ORDER_FILE);
    let raw = std::fs::read_to_string(&file).unwrap_or_default();
    atomic::write(
        &file,
        fantastic_kernel::persistence::order_with(&raw, id).as_bytes(),
    )
}

/// Write one level of the tree under `dir` (which is some `…/agents`), then
/// recurse into each entry's own `agents:`.
fn write_level(
    dir: &std::path::Path,
    list: &[Value],
    seen: &mut Written,
    who: &str,
) -> Result<(), String> {
    for entry in list {
        let obj = entry
            .as_object()
            .ok_or_else(|| crate::text("seed.no_map", &[("dir", &dir.display().to_string())]))?;
        if let Some(bundle) = obj.get("bundle") {
            return Err(match obj.get("id") {
                Some(id) => id_and_bundle(id, bundle, who),
                None => crate::text(
                    "seed.bundle_below",
                    &[
                        ("bundle", &plain(bundle)),
                        ("who", who),
                        ("dir", &dir.display().to_string()),
                    ],
                ),
            });
        }
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| crate::text("seed.no_id", &[("dir", &dir.display().to_string())]))?;
        if obj.contains_key("parent_id") {
            return Err(crate::text("seed.parent_id", &[("id", id)]));
        }
        let here = dir.join(id);
        seen.claim(id, &here, who)?;
        if let Some(module) = obj.get("handler_module").and_then(Value::as_str) {
            seen.bundles.insert(id.to_string(), module.to_string());
        }
        std::fs::create_dir_all(&here).map_err(|e| {
            crate::text(
                "seed.unwritable",
                &[
                    ("path", &here.display().to_string()),
                    ("why", &e.to_string()),
                ],
            )
        })?;

        let mut record: Map<String, Value> = obj.clone();
        let kids = record.remove("agents");
        resolve_root(&mut record);
        atomic::write_yaml(&here.join("agent.yaml"), &Value::Object(record))?;
        place_last(dir, id)?;

        match kids {
            None => {}
            Some(Value::Array(k)) => write_level(&here.join("agents"), &k, seen, who)?,
            Some(_) => return Err(crate::text("seed.agents", &[("id", id)])),
        }
    }
    Ok(())
}

/// Write one blueprint's top level. A top entry is one of
///
/// - an AGENT: written with its own `agents:` beneath it ([`write_level`]);
/// - the ROOT (`id: '@root'`, or the kernel's own root id): its `agents:` written at the top.
///   The root's record is the kernel's, so it carries only `id` and `agents`;
/// - a BUNDLE entry, `bundle: <handler_module>`: a selector of this grammar, never written
///   into a record. It patches EVERY agent an earlier blueprint wrote whose `handler_module`
///   is that bundle: `agents:` written beneath each, and `can:` lines added to each record
///   once the whole blueprint is written ([`add_lines`]). Its other keys are fields of that
///   bundle's own record, set on each ([`set_fields`]): an embedder picks the stock skin by name
///   with `bundle: skin.tools` and `skin: <name>`. One that also names an `id`, or that
///   matches no agent, is refused.
///
/// An agent an earlier blueprint wrote is never named by its id: such a top entry is refused.
fn write_blueprint(
    _cli: &std::path::Path,
    agents_dir: &std::path::Path,
    list: &[Value],
    seen: &mut Written,
    who: &str,
) -> Result<(), String> {
    let earlier = seen.bundles.clone();
    let root_id = fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;
    let mut lines: Vec<(String, Map<String, Value>)> = Vec::new();
    for entry in list {
        let Some(obj) = entry.as_object() else {
            write_level(agents_dir, std::slice::from_ref(entry), seen, who)?;
            continue;
        };
        if let Some(bundle) = obj.get("bundle") {
            if let Some(id) = obj.get("id") {
                return Err(id_and_bundle(id, bundle, who));
            }
            let b = bundle
                .as_str()
                .filter(|b| !b.is_empty())
                .ok_or_else(|| crate::text("seed.no_bundle", &[("who", who)]))?;
            // every other key is a field of the bundle's own record, set on each agent
            let fields: Map<String, Value> = obj
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "bundle" | "agents" | "can"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let can = match obj.get("can") {
                None => None,
                Some(Value::Object(can)) => Some(can),
                Some(_) => return Err(crate::text("seed.bundle_can", &[("b", b), ("who", who)])),
            };
            let kids = match obj.get("agents") {
                None => None,
                Some(Value::Array(k)) => Some(k),
                Some(_) => {
                    return Err(crate::text("seed.bundle_agents", &[("b", b), ("who", who)]))
                }
            };
            let ids: Vec<&String> = earlier
                .iter()
                .filter(|(_, m)| m.as_str() == b)
                .map(|(id, _)| id)
                .collect();
            if ids.is_empty() {
                return Err(crate::text(
                    "seed.bundle_nowhere",
                    &[("b", b), ("who", who)],
                ));
            }
            for id in ids {
                if !fields.is_empty() {
                    set_fields(agents_dir, id, b, &fields, seen, who)?;
                }
                if let Some(can) = can {
                    lines.push((id.clone(), can.clone()));
                }
                if let Some(k) = kids {
                    let under = seen.ids[id].0.join("agents");
                    write_level(&under, k, seen, who)?;
                }
            }
            continue;
        }
        let id = obj.get("id").and_then(Value::as_str);
        if let Some(id) = id.filter(|id| *id == ROOT_PLACEHOLDER || *id == root_id) {
            if let Some(extra) = obj.keys().find(|k| !matches!(k.as_str(), "id" | "agents")) {
                return Err(crate::text(
                    "seed.root_extra",
                    &[("id", id), ("who", who), ("extra", extra)],
                ));
            }
            match obj.get("agents") {
                None => {}
                Some(Value::Array(k)) => write_level(agents_dir, k, seen, who)?,
                Some(_) => return Err(crate::text("seed.agents", &[("id", id)])),
            }
            continue;
        }
        if let Some((id, (_, first))) = id
            .and_then(|id| seen.ids.get(id).map(|w| (id, w)))
            .filter(|(_, (_, first))| first != who)
        {
            return Err(crate::text(
                "seed.written_earlier",
                &[("id", id), ("who", who), ("first", first)],
            ));
        }
        write_level(agents_dir, std::slice::from_ref(entry), seen, who)?;
    }
    add_lines(agents_dir, &lines, seen, who)
}

/// A `bundle: <b>` entry's FIELDS, set on agent `id` (one `b` wrote earlier): each a field of
/// `b`'s own record, judged by the bundle as `update_agent` judges it (`Bundle::check_write`:
/// the field's type, then the bundle's own check, e.g. a skin name the stock list lacks),
/// against the record as written. A field `b`'s record does not declare is refused, and so is a
/// field on a bundle this shell does not register (no record to judge it by).
fn set_fields(
    agents_dir: &std::path::Path,
    id: &str,
    b: &str,
    fields: &Map<String, Value>,
    seen: &Written,
    who: &str,
) -> Result<(), String> {
    let state = agents_dir.parent().unwrap_or(agents_dir);
    let registry = crate::kern::host::registry_with(state, &[]);
    let keys = || fields.keys().cloned().collect::<Vec<_>>().join("`, `");
    let bundle = registry.get(b).ok_or_else(|| {
        crate::text(
            "seed.bundle_unknown",
            &[("b", b), ("who", who), ("keys", &keys())],
        )
    })?;
    let own = bundle
        .record()
        .schema()
        .get("properties")
        .and_then(Value::as_object);
    if let Some(k) = fields
        .keys()
        .find(|k| !own.is_some_and(|p| p.contains_key(*k)))
    {
        return Err(crate::text(
            "seed.bundle_field",
            &[("b", b), ("who", who), ("k", k)],
        ));
    }
    let here = seen
        .ids
        .get(id)
        .map(|(p, _)| p.clone())
        .ok_or_else(|| crate::text("seed.not_written", &[("id", id)]))?;
    let mut rec = record_at(&here)?;
    let fields = bundle
        .check_write("update_agent", fields, &rec, Some(id))
        .map_err(|r| {
            crate::text(
                "seed.bundle_refused",
                &[
                    ("b", b),
                    ("who", who),
                    ("id", id),
                    (
                        "why",
                        &fantastic_kernel::error_text(&r).unwrap_or_else(|| r.to_string()),
                    ),
                ],
            )
        })?;
    rec.extend(fields);
    atomic::write_yaml(&here.join("agent.yaml"), &Value::Object(rec))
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
        _ => Err(crate::text(
            "seed.no_record",
            &[("path", &at.display().to_string())],
        )),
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
        return held.get("update").is_some() || want.as_array().is_some_and(|w| w.iter().all(has));
    }
    held.get(key) == Some(want)
}

/// Add each bundle entry's `can` to the record of every agent it selects, after the whole
/// blueprint is written (a line may name an agent the same blueprint writes further down).
///
/// A line on a target the record holds no line on is written as given; on a target it
/// holds one on, the levels are merged: `call` verbs join, another level is added when
/// the record holds none of it and must be the same when it does.
///
/// Each line is checked as the kernel checks a line handed out (ancestor cap): every
/// ancestor of the agent whose tree does not hold the target holds the line too, on the
/// target or on one of its ancestors. The root holds every line.
fn add_lines(
    agents_dir: &std::path::Path,
    lines: &[(String, Map<String, Value>)],
    seen: &Written,
    who: &str,
) -> Result<(), String> {
    let root_id = fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;
    let at = |id: &str| seen.ids.get(id).map(|(p, _)| p.clone());
    // merge first: a line may be held by an ancestor's line this same blueprint adds
    let mut added: Vec<(String, String, Map<String, Value>)> = Vec::new();
    for (id, can) in lines {
        let here = at(id).ok_or_else(|| crate::text("seed.not_written", &[("id", id)]))?;
        let mut rec = record_at(&here)?;
        let held = rec
            .entry("can")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| crate::text("seed.can", &[("id", id)]))?;
        for (target, line) in can {
            let target = if target == ROOT_PLACEHOLDER {
                root_id.to_string()
            } else {
                target.clone()
            };
            let line = line.as_object().ok_or_else(|| {
                crate::text(
                    "seed.line_in",
                    &[("id", id), ("target", &target), ("who", who)],
                )
            })?;
            let slot = held
                .entry(target.clone())
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or_else(|| crate::text("seed.line", &[("id", id), ("target", &target)]))?;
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
                        return Err(crate::text(
                            "seed.line_clash",
                            &[
                                ("id", id),
                                ("key", key),
                                ("have", &have.to_string()),
                                ("target", &target),
                                ("who", who),
                                ("want", &want.to_string()),
                            ],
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
            chain(
                agents_dir,
                &at(target).ok_or_else(|| {
                    crate::text(
                        "seed.line_nowhere",
                        &[("who", who), ("id", id), ("target", target)],
                    )
                })?,
            )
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
            let reach = target_chain
                .iter()
                .map(String::as_str)
                .chain(std::iter::once(target.as_str()));
            let held_by = |key: &str, want: &Value| {
                reach
                    .clone()
                    .any(|t| a_can.get(t).is_some_and(|h| covers(h, key, want)))
            };
            if let Some((key, want)) = line.iter().find(|(k, w)| !held_by(k, w)) {
                return Err(crate::text(
                    "seed.line_unheld",
                    &[
                        ("who", who),
                        ("id", id),
                        ("key", key),
                        ("want", &want.to_string()),
                        ("target", target),
                        ("a", a),
                    ],
                ));
            }
        }
    }
    Ok(())
}

/// Init: write every record the blueprint names.
///
/// A partial tree is left in place on failure; [`seed_dir_with`] writes it beside the state
/// folder and takes it away.
#[cfg(test)]
pub fn write_all(paths: &Paths) -> Result<(), String> {
    write_from(&paths.store, &[BLUEPRINT])
}

/// THE HOST ENTRY POINT: seed the state folder `state` the way the `fantastic` CLI does on a first
/// run. A launcher (fantastic's own, or an embedder's) calls this before `main_with` when `starts_kernel(argv)`.
///
/// Idempotent: when `state` already exists it writes nothing and
/// returns `Ok(false)`; otherwise it writes the blueprint tree (the root's
/// children and theirs) and returns `Ok(true)`. Refuses the fantastic home
/// itself, like the CLI. The error text is the writer's.
pub fn seed_dir(state: &std::path::Path) -> Result<bool, String> {
    seed_dir_with(state, &[])
}

/// [`seed_dir`] plus an embedder's own blueprints, written after the stock one,
/// in order, by the same writer and under the same rules (no `parent_id`,
/// `@root` resolved, disk position is the parent). Ids land as written.
///
/// An embedder reaches the agents an earlier blueprint wrote BY BUNDLE, never by their ids:
/// a top entry `bundle: <handler_module>` (a selector, not a record field) patches every
/// such agent of that bundle with its `agents:` (written beneath each), its `can:` (lines
/// merged into each record, each held by the agent's ancestors) and its other keys, fields of
/// that bundle's own record set on each ([`set_fields`]). A top entry `id: '@root'` writes its
/// `agents:` at the top. Refused, naming what is wrong: a top entry naming an earlier agent's
/// id, an entry naming both `id` and `bundle`, a `bundle:` matching no agent, a field its
/// bundle's own record does not declare or its bundle refuses, any other key on `id: '@root'`,
/// and any other reuse of an id, naming both writers ([`write_blueprint`]). On a refusal
/// nothing is left on disk.
///
/// The one stock agent an embedder may bring itself is the AI chat `lead`: with an agent of that
/// id in a blueprint, the stock one is not written.
///
/// An embedder's blueprint may carry `root:`, fields of the kernel's root (never one the
/// stock blueprint sets): they are kept in [`PRODUCT_ROOT_FIELDS`] and the first boot sets
/// them, each while the root lacks it, as the stock ones.
pub fn seed_dir_with(state: &std::path::Path, blueprints: &[&str]) -> Result<bool, String> {
    if state.exists() {
        return Ok(false);
    }
    fantastic_kernel::bootstrap::refuse_home_as_state_dir(
        state,
        fantastic_kernel::bootstrap::fantastic_home().as_deref(),
    )
    .map_err(|e| e.to_string())?;
    let mut texts = vec![BLUEPRINT];
    texts.extend_from_slice(blueprints);
    // WHOLE OR NOT THERE: written beside the state folder and renamed onto it, so a start
    // cut part way leaves no part of a tree a later one would take as complete.
    let mut name = state.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let part = state.with_file_name(name);
    let failed = |e: std::io::Error| {
        crate::text(
            "seed.unwritable",
            &[
                ("path", &state.display().to_string()),
                ("why", &e.to_string()),
            ],
        )
    };
    if part.exists() {
        std::fs::remove_dir_all(&part).map_err(failed)?;
    }
    let written =
        write_from(&part, &texts).and_then(|()| std::fs::rename(&part, state).map_err(failed));
    if written.is_err() {
        let _ = std::fs::remove_dir_all(&part);
    }
    written?;
    Ok(true)
}

/// `write_all` over explicit blueprint texts (the first is the stock one), so
/// tests can prove the writer's refusals without editing the shipped file.
fn write_from(state: &std::path::Path, texts: &[&str]) -> Result<(), String> {
    // Parse every blueprint before the first write: a text that does not parse
    // must not leave a half-seeded store behind.
    let mut lists = texts
        .iter()
        .map(|t| entries(t))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some((stock, more)) = lists.split_first_mut() {
        if more.iter().any(|l| writes(l, STOCK_CHAT)) {
            without(stock, STOCK_CHAT);
        }
    }
    let mut root = Map::new();
    for (i, t) in texts.iter().enumerate().skip(1) {
        root.extend(product_root(t, &format!("blueprint {i}"))?);
    }
    let cli = state.join("cli");
    std::fs::create_dir_all(&cli).map_err(|e| {
        crate::text(
            "seed.unwritable",
            &[
                ("path", &cli.display().to_string()),
                ("why", &e.to_string()),
            ],
        )
    })?;

    // NOT WRITTEN HERE: `.fantastic/agent.yaml`. The kernel creates the root
    // itself on first boot, with its own id and a freshly minted guid. Writing it
    // from here would be this shell guessing at a record the kernel owns.
    let agents = state.join("agents");
    let mut seen = Written::default();
    for (i, list) in lists.iter().enumerate() {
        let who = if i == 0 {
            crate::text("seed.stock", &[])
        } else {
            format!("blueprint {i}")
        };
        write_blueprint(&cli, &agents, list, &mut seen, &who)?;
    }
    if !root.is_empty() {
        let file = state.join(PRODUCT_ROOT_FIELDS);
        let text = serde_yaml::to_string(&root)
            .map_err(|e| crate::text("seed.yaml", &[("why", &e.to_string())]))?;
        std::fs::write(&file, text).map_err(|e| {
            crate::text(
                "seed.unwritable",
                &[
                    ("path", &file.display().to_string()),
                    ("why", &e.to_string()),
                ],
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The root's id, as the kernel names it — never spelled in the tui.
    const ROOT_ID: &str = fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;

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

        // Level one: exactly these nodes, the root's children (#1270: no record stands for
        // the person). The kernel reads the parent off the directory.
        let mut lvl1: Vec<String> = std::fs::read_dir(p.store.join("agents"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        lvl1.sort();
        assert_eq!(
            lvl1,
            vec![
                "background",
                "canvas_root",
                "cli_credentials",
                "exec",
                "files",
                "home",
                "kernel_memory",
                "keychain_credentials",
                "memory",
                "page_credentials",
                "programs",
                "setup",
                "sidebar",
                "skin",
                "store",
                "tui",
                "web"
            ]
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
        // the KERNEL'S store and the AI store are sqlite files
        assert_eq!(f["memory_store_id"], json!("kernel_memory"));
        // the records' store is named, not looked for
        assert_eq!(f["store_id"], json!("store"));
        let list = entries(BLUEPRINT).unwrap();
        let km = list
            .iter()
            .find(|e| e["id"] == json!("kernel_memory"))
            .expect("the kernel's store is a root child");
        assert_eq!(
            km["handler_module"],
            json!(fantastic_sqlite_store::HANDLER_MODULE)
        );
        assert!(
            km.get("synchronous").is_none_or(|s| s != "off"),
            "never off"
        );
        let mem = list
            .iter()
            .find(|e| e["id"] == json!("memory"))
            .expect("the store is in the blueprint");
        assert_eq!(
            mem["handler_module"],
            json!(fantastic_sqlite_store::HANDLER_MODULE)
        );
    }

    /// #920: the root names what the kernel itself uses (its stores), and each field names a
    /// record the blueprint writes; host code finds every other agent by what it is.
    #[test]
    fn the_roots_fields_name_the_blueprints_stores() {
        let f = root_fields().unwrap();
        fn all(list: &[Value], out: &mut Vec<String>) {
            for e in list {
                if let Some(id) = e["id"].as_str() {
                    out.push(id.to_string());
                }
                if let Some(kids) = e["agents"].as_array() {
                    all(kids, out);
                }
            }
        }
        let mut written = Vec::new();
        all(&entries(BLUEPRINT).unwrap(), &mut written);
        assert!(f.contains_key("memory_store_id") && f.contains_key("store_id"));
        for (field, id) in &f {
            let id = id.as_str().unwrap_or_default();
            assert!(
                written.iter().any(|w| w == id),
                "`{field}: {id}` is a blueprint record"
            );
        }
    }

    /// Every record the writer put on disk: `id → (parent id, can)`, the parent read off
    /// the directory it sits in (`None` for a level-one record: the kernel's root).
    fn tree(p: &Paths) -> std::collections::BTreeMap<String, (Option<String>, Value)> {
        fn walk(
            dir: &std::path::Path,
            parent: Option<&str>,
            out: &mut std::collections::BTreeMap<String, (Option<String>, Value)>,
        ) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.filter_map(Result::ok) {
                let id = e.file_name().to_string_lossy().into_owned();
                let r = crate::atomic::read_yaml(&e.path().join("agent.yaml"))
                    .unwrap_or_else(|e| panic!("{e}"));
                out.insert(
                    id.clone(),
                    (
                        parent.map(str::to_string),
                        r.get("can").cloned().unwrap_or(Value::Null),
                    ),
                );
                walk(&e.path().join("agents"), Some(&id), out);
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(&p.store.join("agents"), None, &mut out);
        out
    }

    /// The blueprint's records: `id → (parent id, can)`, `None` for a level-one record,
    /// a line on `@root` under the kernel's root id, as the writer puts them.
    fn blueprint_tree() -> std::collections::BTreeMap<String, (Option<String>, Value)> {
        fn walk(
            list: &[Value],
            parent: Option<&str>,
            out: &mut std::collections::BTreeMap<String, (Option<String>, Value)>,
        ) {
            for e in list {
                let id = e["id"].as_str().expect("an id").to_string();
                let mut record = e.as_object().cloned().expect("a record");
                resolve_root(&mut record);
                let can = record.remove("can").unwrap_or(Value::Null);
                out.insert(id.clone(), (parent.map(str::to_string), can));
                walk(
                    e["agents"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                    Some(&id),
                    out,
                );
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(&entries(BLUEPRINT).unwrap(), None, &mut out);
        out
    }

    #[test]
    fn the_seeded_tree_and_its_lines_are_the_blueprints() {
        let p = sandbox("initial");
        write_all(&p).unwrap();
        assert_eq!(tree(&p), blueprint_tree());
        let _ = std::fs::remove_dir_all(&p.work);
    }

    /// ONE KEY STORE PER TRUST AREA (#918): the page's and the shell's, both beside the
    /// agents that use them. The web host names the page's (its `request` reads a host's key
    /// there); the main canvas holds `get` on both (the cap of the key lines its cells'
    /// records carry), the garage `get` on the page's only, and no line names any other store.
    #[test]
    fn each_trust_area_names_its_own_key_store() {
        let p = sandbox("stores");
        write_all(&p).unwrap();
        let t = tree(&p);
        for s in [
            "page_credentials",
            "cli_credentials",
            "keychain_credentials",
        ] {
            assert_eq!(
                t[s],
                (None, Value::Null),
                "{s} sits under the root and holds no line"
            );
            assert_eq!(
                rec(&p, &format!("{s}/agent.yaml"))["handler_module"],
                json!("credential_store.tools")
            );
        }
        assert_eq!(
            rec(&p, "web/agent.yaml")["credential_store_id"],
            json!("page_credentials")
        );
        let get = json!({"call": ["get"]});
        let root = &t["canvas_root"].1;
        assert_eq!(
            (&root["page_credentials"], &root["cli_credentials"]),
            (&get, &get)
        );
        let garage = &t["canvas_garage"].1;
        assert_eq!(garage["page_credentials"], get);
        assert!(garage.get("cli_credentials").is_none());
        assert_eq!(
            garage["canvas_garage"]["create"]["what"]["anthropic_backend.tools"]["can"],
            json!({"page_credentials": get})
        );
        let stores = [
            "page_credentials",
            "cli_credentials",
            "keychain_credentials",
        ];
        for (id, (_, can)) in &t {
            for target in can
                .as_object()
                .map(|m| m.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default()
            {
                assert!(
                    t.contains_key(&target) || target == ROOT_ID || target == "$parent",
                    "{id} names no agent: {target}"
                );
                if target.ends_with("credentials") {
                    assert!(stores.contains(&target.as_str()), "{id}: {target}");
                }
            }
        }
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
        let e = rec(&p, "exec/agent.yaml");
        // A leg with no `allowed` runs nothing; who may call it is the callers' lines.
        assert_eq!(e["allowed"], json!([".*"]));
        assert!(e.get("can").is_none(), "exec holds no lines");
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn files_exposes_the_project_folder() {
        let p = sandbox("files");
        write_all(&p).unwrap();
        let f = rec(&p, "files/agent.yaml");
        assert_eq!(f["root"], ".");
        // the whole project root: the file views over it read, list and watch it
        assert_eq!(f["allow"], serde_json::json!(["."]));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn init_writes_no_roster_file() {
        let p = sandbox("noroster");
        write_all(&p).unwrap();
        assert!(
            !p.store.join("kernel.yaml").exists(),
            "every agent is a record under agents/"
        );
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
        let s = rec(&p, "store/agent.yaml");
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
        assert!(
            x["can"].get(ROOT_PLACEHOLDER).is_none(),
            "the placeholder never reaches disk"
        );
        assert_eq!(x["can"][ROOT_ID], json!({"call": ["reflect"]}));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    /// The lines a `create` line forces on what it makes name the root the same way.
    #[test]
    fn a_root_line_forced_on_a_new_agent_names_the_kernels_own_root() {
        let p = sandbox("root_id_made");
        write_from(&p.store, &["agents:\n  - id: x\n    handler_module: ram_store.tools\n    can:\n      x: {create: {who: ['*'], what: {ram_store.tools: {can: {'@root': {call: [reflect]}}}}}}\n"])
            .unwrap();
        let x = rec(&p, "x/agent.yaml");
        assert_eq!(
            x["can"]["x"]["create"]["what"]["ram_store.tools"]["can"],
            json!({ROOT_ID: {"call": ["reflect"]}})
        );
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn a_product_blueprints_root_fields_wait_for_the_first_boot_beside_the_stock_ones() {
        let p = sandbox("product_root");
        write_from(
            &p.store,
            &[BLUEPRINT, "root:\n  position_creates: false\nagents: []\n"],
        )
        .unwrap();
        let f = root_fields_of(&p.store).unwrap();
        assert_eq!(f["position_creates"], json!(false));
        assert_eq!(f["store_id"], json!("store"), "the stock ones stay");
        // the stock blueprint's own fields are not a product's to set
        let q = sandbox("product_root_stock");
        let err = write_from(
            &q.store,
            &[BLUEPRINT, "root:\n  store_id: mine\nagents: []\n"],
        )
        .unwrap_err();
        assert!(err.contains("root.store_id"), "{err}");
        // no product `root:`: only the stock fields
        let r = sandbox("product_root_none");
        write_from(&r.store, &[BLUEPRINT]).unwrap();
        assert_eq!(root_fields_of(&r.store).unwrap(), root_fields().unwrap());
        for x in [p, q, r] {
            let _ = std::fs::remove_dir_all(&x.work);
        }
    }

    fn snapshot(root: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(
            base: &std::path::Path,
            d: &std::path::Path,
            out: &mut std::collections::BTreeMap<String, Vec<u8>>,
        ) {
            for e in std::fs::read_dir(d).unwrap().filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else {
                    // `/`-joined whatever the OS: the keys are compared with `agents/<id>/agent.yaml`
                    let rel = p
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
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
        for k in [
            "kernel_memory",
            "memory",
            "store",
            "exec",
            "files",
            "web",
            "canvas_root",
        ] {
            assert!(sa.contains_key(&format!("agents/{k}/agent.yaml")), "{k}");
        }
        assert!(
            !sa.contains_key("agent.yaml"),
            "the kernel owns the root record"
        );
        let _ = std::fs::remove_dir_all(&a.work);
        let _ = std::fs::remove_dir_all(&b.work);
    }

    #[test]
    fn seed_dir_twice_changes_nothing() {
        let p = sandbox("seed_twice");
        assert_eq!(seed_dir(&p.store), Ok(true));
        let f = p.store.join("agents/files/agent.yaml");
        let mut text = std::fs::read_to_string(&f).unwrap();
        text.push_str("# marker\n");
        std::fs::write(&f, &text).unwrap();
        let before = snapshot(&p.store);
        assert_eq!(seed_dir(&p.store), Ok(false));
        assert_eq!(snapshot(&p.store), before);
        assert!(std::fs::read_to_string(&f).unwrap().contains("# marker"));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    /// #1323: a first start cut part way leaves no state folder, so the next one writes the
    /// whole tree and does not take a part of it as complete.
    #[test]
    fn a_seed_cut_part_way_is_written_whole_by_the_next_start() {
        let p = sandbox("seed_cut");
        let (good, bad) = (
            "agents:\n  - id: probe\n",
            "agents:\n  - id: probe\n  - id: probe\n",
        );
        // refused on its last entry, after the stock tree is written
        assert!(seed_dir_with(&p.store, &[bad]).is_err());
        assert!(!p.store.exists(), "a part of a tree is no state folder");
        // what a killed start leaves beside it
        let cut = p.work.join(".fantastic.tmp/agents/half");
        std::fs::create_dir_all(&cut).unwrap();
        std::fs::write(cut.join("agent.yaml"), "id: half\n").unwrap();
        assert_eq!(seed_dir_with(&p.store, &[good]), Ok(true));
        assert!(p.store.join("agents/probe/agent.yaml").exists());
        assert!(!p.store.join("agents/half").exists());
        let beside = std::fs::read_dir(&p.work).unwrap().count();
        assert_eq!(beside, 1, "the state folder alone is left");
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
        let (p, r) = seed_with(
            "emb_top",
            "agents:\n  - id: probe\n    handler_module: ram_store.tools\n",
        );
        assert_eq!(r, Ok(true));
        assert_eq!(rec(&p, "probe/agent.yaml")["id"], "probe");
        assert!(p.store.join("agents/memory/agent.yaml").is_file());
        assert!(p
            .store
            .join("agents/web/agents/static_files/agent.yaml")
            .is_file());
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn a_parent_entry_places_children_under_a_stock_agent_and_leaves_its_record() {
        let plain = sandbox("emb_plain");
        write_all(&plain).unwrap();
        let (p, r) = seed_with(
            "emb_parent",
            "agents:\n  - bundle: sidebar.tools\n    agents:\n      - id: probe2\n        handler_module: ram_store.tools\n        can:\n          '@root': {call: ['*']}\n",
        );
        assert_eq!(r, Ok(true));
        let kid = rec(&p, "sidebar/agents/probe2/agent.yaml");
        assert_eq!(kid["id"], "probe2");
        assert!(kid["can"].get(ROOT_PLACEHOLDER).is_none());
        assert_eq!(kid["can"][ROOT_ID], json!({"call": ["*"]}));
        assert_eq!(
            rec(&p, "sidebar/agent.yaml"),
            rec(&plain, "sidebar/agent.yaml")
        );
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
        assert!(
            !p.store.join("agent.yaml").exists(),
            "the root record stays the kernel's"
        );
        let _ = std::fs::remove_dir_all(&p.work);
        // the root's record is the kernel's: no line is added to it
        let (p, r) = seed_with(
            "emb_root_can",
            "agents:\n  - id: '@root'\n    can:\n      files: {call: [reflect]}\n",
        );
        assert!(r.unwrap_err().contains("`can`"));
        let _ = std::fs::remove_dir_all(&p.work);
        // a line on an agent no blueprint writes
        let (p, r) = seed_with(
            "emb_line",
            "agents:\n  - bundle: sidebar.tools\n    can:\n      probe: {call: [ping]}\n",
        );
        assert!(r.unwrap_err().contains("probe"));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    /// An embedder picks the stock skin and background by name: a `bundle:` entry's own
    /// fields land in the stock records, the rest of each record as the stock wrote it.
    #[test]
    fn a_bundle_entry_sets_its_bundles_own_record_fields() {
        let plain = sandbox("emb_fields_plain");
        write_all(&plain).unwrap();
        let (p, r) = seed_with(
            "emb_fields",
            "agents:\n  - bundle: skin.tools\n    skin: day\n  - bundle: background.tools\n    background: plasma-waves\n",
        );
        assert_eq!(r, Ok(true));
        let mut skin = rec(&plain, "skin/agent.yaml");
        skin["skin"] = json!("day");
        assert_eq!(rec(&p, "skin/agent.yaml"), skin);
        assert_eq!(
            rec(&p, "background/agent.yaml")["background"],
            "plasma-waves"
        );
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    /// The bundle judges the fields as `update_agent` does: a name its list lacks, a field
    /// every record has but its own record does not declare, and a field of no record are
    /// each refused, with the bundle's own words.
    #[test]
    fn a_bundle_entry_field_the_bundle_refuses_is_refused() {
        for (tag, bp, says) in [
            (
                "emb_fields_name",
                "agents:\n  - bundle: skin.tools\n    skin: nope\n",
                "nope",
            ),
            (
                "emb_fields_common",
                "agents:\n  - bundle: skin.tools\n    display_name: mine\n",
                "skin.tools's own record does not declare",
            ),
            (
                "emb_fields_none",
                "agents:\n  - bundle: background.tools\n    colour: red\n",
                "`colour`",
            ),
        ] {
            let (p, r) = seed_with(tag, bp);
            let e = r.expect_err(tag);
            assert!(e.contains(says), "{tag}: {e}");
            let _ = std::fs::remove_dir_all(&p.work);
        }
    }

    /// The page leg of an embedder: its blueprint writes an agent under the stock sidebar
    /// (`sidebar.tools`) and gives the page's leg (`web_ws.tools`, the stock `canvas_ws`) a
    /// line on it (the stock `web` above it holds the line, on `sidebar`).
    #[test]
    fn a_parent_entry_adds_the_lines_its_ancestors_hold_to_a_stock_record() {
        let plain = sandbox("emb_can_plain");
        write_all(&plain).unwrap();
        let bp = "agents:\n  - bundle: sidebar.tools\n    agents:\n      - id: probe\n        handler_module: ram_store.tools\n  - bundle: web_ws.tools\n    can:\n      probe: {call: [reflect, watch]}\n      programs: {call: [run, list]}\n      '@root': {call: [reflect]}\n";
        let (p, r) = seed_with("emb_can", "agents:\n  - bundle: sidebar.tools\n    agents:\n      - id: probe\n        handler_module: ram_store.tools\n  - bundle: web_ws.tools\n    can:\n      probe: {call: [reflect, watch]}\n");
        assert_eq!(r, Ok(true));
        let ws = "web/agents/canvas_ws/agent.yaml";
        let mut want = rec(&plain, ws);
        want["can"]["probe"] = json!({"call": ["reflect", "watch"]});
        assert_eq!(
            rec(&p, ws),
            want,
            "the line is added; every other field and line stays"
        );
        let _ = std::fs::remove_dir_all(&p.work);
        // `list` on `programs`: the stock `web` holds no such verb there, so the leg may not
        let (p, r) = seed_with("emb_can_cap", bp);
        let err = r.unwrap_err();
        assert!(
            err.contains("canvas_ws") && err.contains("programs") && err.contains("`web`"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    #[test]
    fn a_parent_entrys_line_merges_into_the_line_the_record_holds() {
        let plain = sandbox("emb_merge_plain");
        write_all(&plain).unwrap();
        let ws = "web/agents/canvas_ws/agent.yaml";
        let held = rec(&plain, ws)["can"]["exec"]["call"]
            .as_array()
            .unwrap()
            .clone();
        // `watch` is held already, `status` too: nothing new, and nothing doubled
        let (p, r) = seed_with(
            "emb_merge",
            "agents:\n  - bundle: web_ws.tools\n    can:\n      exec: {call: [watch, status]}\n",
        );
        assert_eq!(r, Ok(true));
        assert_eq!(rec(&p, ws)["can"]["exec"]["call"], Value::Array(held));
        let _ = std::fs::remove_dir_all(&p.work);
        // a call line beside a held one: another level is added beside it
        let p = sandbox("emb_merge_create");
        let first = "agents:\n  - bundle: sidebar.tools\n    agents:\n      - id: probe\n        handler_module: ram_store.tools\n        can:\n          probe: {call: [send]}\n";
        let second = "agents:\n  - bundle: ram_store.tools\n    can:\n      probe: {create: {who: ['*'], what: '*'}}\n";
        assert_eq!(seed_dir_with(&p.store, &[first, second]), Ok(true));
        assert_eq!(
            rec(&p, "sidebar/agents/probe/agent.yaml")["can"]["probe"],
            json!({"call": ["send"], "create": {"who": ["*"], "what": "*"}})
        );
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    /// #1271 U5: a `bundle:` entry patches every agent of that bundle: both sqlite stores get
    /// the line, every other field and record stays.
    #[test]
    fn a_bundle_entry_adds_its_line_to_every_agent_of_that_bundle() {
        let plain = sandbox("emb_bundle_plain");
        write_all(&plain).unwrap();
        let (p, r) = seed_with(
            "emb_bundle",
            "agents:\n  - bundle: sqlite_store.tools\n    can:\n      files: {call: [list]}\n",
        );
        assert_eq!(r, Ok(true));
        for s in ["kernel_memory", "memory"] {
            let at = format!("{s}/agent.yaml");
            let mut want = rec(&plain, &at);
            want["can"]["files"] = json!({"call": ["list"]});
            assert_eq!(rec(&p, &at), want, "{s}");
        }
        assert_eq!(rec(&p, "files/agent.yaml"), rec(&plain, "files/agent.yaml"));
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    #[test]
    fn a_bundle_entry_matching_no_agent_is_refused_by_name() {
        let (p, r) = seed_with(
            "emb_bundle_none",
            "agents:\n  - bundle: nothing.tools\n    can:\n      files: {call: [list]}\n",
        );
        let err = r.unwrap_err();
        assert!(
            err.contains("nothing.tools") && err.contains("matches no agent"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn an_entry_naming_both_id_and_bundle_is_refused_by_name() {
        let (p, r) = seed_with(
            "emb_id_bundle",
            "agents:\n  - id: probe\n    bundle: sqlite_store.tools\n    can:\n      files: {call: [list]}\n",
        );
        let err = r.unwrap_err();
        assert!(
            err.contains("`id: probe`") && err.contains("`bundle: sqlite_store.tools`"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&p.work);
        // nested too: `bundle` is never a record field
        let (p, r) = seed_with(
            "emb_id_bundle_kid",
            "agents:\n  - id: probe\n    handler_module: ram_store.tools\n    agents:\n      - id: kid\n        bundle: ram_store.tools\n",
        );
        let err = r.unwrap_err();
        assert!(
            err.contains("`id: kid`") && err.contains("`bundle: ram_store.tools`"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn a_parent_entry_with_another_field_is_refused() {
        let (p, r) = seed_with(
            "emb_field",
            "agents:\n  - bundle: sidebar.tools\n    handler_module: x\n",
        );
        let err = r.unwrap_err();
        assert!(
            err.contains("sidebar.tools") && err.contains("handler_module"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&p.work);
    }

    #[test]
    fn an_id_clash_with_the_stock_tree_is_refused_naming_both() {
        let (p, r) = seed_with(
            "emb_clash",
            "agents:\n  - id: probe\n    agents:\n      - id: memory\n",
        );
        let err = r.unwrap_err();
        assert!(
            err.contains("memory") && err.contains("blueprint 1") && err.contains("stock"),
            "{err}"
        );
        let (p2, r2) = seed_with(
            "emb_clash_top",
            "agents:\n  - id: exec\n    handler_module: x\n",
        );
        // a top entry naming a stock agent's id: a later blueprint patches by bundle only
        let err = r2.unwrap_err();
        assert!(
            err.contains("exec") && err.contains("stock") && err.contains("bundle"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&p.work);
        let _ = std::fs::remove_dir_all(&p2.work);
    }

    /// A product with a `lead` of its own (#1492): it is the only one, wherever the product puts
    /// it; the rest of the stock tree stands. A product with none keeps the stock chat.
    #[test]
    fn a_products_own_lead_takes_the_place_of_the_stock_chat() {
        let stock = "canvas_root/agents/lead/agent.yaml";
        let at = |p: &Paths, file: &str| p.store.join("agents").join(file).is_file();
        let (plain, r) = seed_with("emb_no_lead", "agents:\n  - id: probe\n");
        assert_eq!(r, Ok(true));
        assert!(at(&plain, stock));
        for (tag, bp, its) in [
            (
                "emb_lead",
                "agents:\n  - id: '@root'\n    agents:\n      - id: lead\n        handler_module: x\n",
                "lead/agent.yaml",
            ),
            (
                "emb_lead_below",
                "agents:\n  - bundle: sidebar.tools\n    agents:\n      - id: lead\n        handler_module: x\n",
                "sidebar/agents/lead/agent.yaml",
            ),
        ] {
            let (p, r) = seed_with(tag, bp);
            assert_eq!(r, Ok(true), "{tag}");
            assert_eq!(rec(&p, its)["handler_module"], "x");
            assert!(!at(&p, stock), "{tag}");
            assert!(at(&p, "canvas_root/agents/canvas_garage/agent.yaml"));
            let order = std::fs::read_to_string(p.store.join("agents/canvas_root/children.yaml"));
            assert!(!order.unwrap().contains("lead"), "{tag}");
            let _ = std::fs::remove_dir_all(&p.work);
        }
        let _ = std::fs::remove_dir_all(&plain.work);
    }

    #[test]
    fn a_second_embedder_blueprint_clashing_with_the_first_is_refused() {
        let p = sandbox("emb_two");
        let a = "agents:\n  - id: probe\n";
        let b = "agents:\n  - id: other\n    agents:\n      - id: probe\n";
        let err = seed_dir_with(&p.store, &[a, b]).unwrap_err();
        assert!(
            err.contains("probe") && err.contains("blueprint 1") && err.contains("blueprint 2"),
            "{err}"
        );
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

    /// The product's `root:` fields are read back at every boot: a file that cannot be read or
    /// does not parse stops it, named, and no field is dropped silently.
    #[test]
    fn root_fields_that_cannot_be_read_are_refused_by_their_file() {
        let p = sandbox("root_fields_bad");
        let file = p.store.join(PRODUCT_ROOT_FIELDS);
        // a folder in its place: there, and not readable as a file
        std::fs::create_dir_all(&file).unwrap();
        let named = |r: Result<Map<String, Value>, String>| {
            let e = r.unwrap_err();
            assert!(e.starts_with(&file.display().to_string()), "{e}");
        };
        named(root_fields_of(&p.store));
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, "- a list\n").unwrap();
        named(root_fields_of(&p.store));
        let _ = std::fs::remove_dir_all(&p.work);
    }

    /// Every blueprint that does not say what it means is refused by what is wrong with it,
    /// and nothing is left on disk: neither the state folder nor the part beside it.
    #[test]
    fn a_blueprint_that_does_not_say_what_it_means_is_refused_and_writes_nothing() {
        let own = "agents:\n  - id: mine\n    handler_module: mine.tools\n    can: {files: {create: {who: ['*'], what: a}}}\n";
        let bad_can = "agents:\n  - id: mine\n    handler_module: mine.tools\n    can: 3\n";
        let bad_line =
            "agents:\n  - id: mine\n    handler_module: mine.tools\n    can: {files: 3}\n";
        for (blueprints, says) in [
            (vec!["root: [a]\nagents: []\n"], "`root:` in blueprint 1 must be a map"),
            (vec!["agents: {a: 1}\n"], "top level must be `agents: [...]`"),
            (vec!["agents: [\n"], "blueprint: "),
            (vec!["agents: [probe]\n"], "is not a map"),
            (vec!["agents:\n  - handler_module: a.tools\n"], "has no `id`"),
            (vec!["agents:\n  - id: ''\n"], "has no `id`"),
            (vec!["agents:\n  - id: probe\n    agents: 3\n"], "`probe.agents` must be a list"),
            (vec!["agents:\n  - id: '@root'\n    agents: 3\n"], "`@root.agents` must be a list"),
            (
                vec!["agents:\n  - id: probe\n    agents:\n      - bundle: skin.tools\n"],
                "a `bundle:` entry is a top entry",
            ),
            (vec!["agents:\n  - bundle: 3\n"], "must name a bundle"),
            (vec!["agents:\n  - bundle: skin.tools\n    can: [a]\n"], "`can` must be a map"),
            (vec!["agents:\n  - bundle: skin.tools\n    agents: {}\n"], "`agents` must be a list"),
            (
                vec!["agents:\n  - bundle: skin.tools\n    can: {files: 3}\n"],
                "`skin.can.files` in blueprint 1 must be a map",
            ),
            (
                vec![own, "agents:\n  - bundle: mine.tools\n    colour: red\n"],
                "mine.tools is no stock bundle",
            ),
            (
                vec![bad_can, "agents:\n  - bundle: mine.tools\n    can: {files: {call: [list]}}\n"],
                "`mine.can` is not a map",
            ),
            (
                vec![bad_line, "agents:\n  - bundle: mine.tools\n    can: {files: {call: [list]}}\n"],
                "`mine.can.files` is not a map",
            ),
            (
                vec![
                    own,
                    "agents:\n  - bundle: mine.tools\n    can: {files: {create: {who: ['*'], what: b}}}\n",
                ],
                "does not merge into it",
            ),
        ] {
            let p = sandbox("refused");
            let e = seed_dir_with(&p.store, &blueprints).expect_err(says);
            assert!(e.contains(says), "{says}: {e}");
            let left = std::fs::read_dir(&p.work).unwrap().count();
            assert_eq!(left, 0, "{says}: a refused seed leaves nothing");
            let _ = std::fs::remove_dir_all(&p.work);
        }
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
