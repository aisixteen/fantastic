//! Agent lifecycle: create, delete (with depth-first cascade +
//! on_delete hooks + disk cleanup), update.
//!
//! `create_agent` is dispatched on a parent — the new agent becomes
//! its child under `<parent.root_path>/agents/<new_id>/`. Substrate
//! mints the id from the bundle name + a 6-hex token unless caller
//! supplies one.
//!
//! `delete_agent` is dispatched on the substrate (target id in
//! payload). It refuses if the agent carries `delete_lock: true`.
//! Otherwise it walks the subtree depth-first, calls each bundle's
//! `on_delete` hook BEFORE unregistering from `kernel.agents`, and
//! rmtrees the dir (unless the agent is ephemeral).
//!
//! `delete_agent keep_memory:true` tells the subtree's hooks to leave the
//! agents' persisted memory-store rows ([`keep_memory`]); by default an AI
//! agent's rows are purged with it.
//!
//! THE CRATE-PRIVATE BOUNDARY. The `create_agent` and `delete_agent` bodies take
//! the creator as an argument, so only the kernel calls them, for its own verb.
//! A bundle that acts for its asker calls the verb with [`Kernel::call_for`] (the
//! [`crate::Asker`] its dispatch captured), which reads the origin scope inside the
//! kernel.
//! Neither body, nor the unchecked tree load, is reachable from outside:
//!
//! ```compile_fail
//! # async fn f(k: std::sync::Arc<fantastic_kernel::Kernel>, a: fantastic_kernel::declared::kernel::CreateAgent) {
//! let _ = fantastic_kernel::lifecycle::create_agent(&k, None, a).await;
//! # }
//! ```
//!
//! ```compile_fail
//! # async fn f(k: std::sync::Arc<fantastic_kernel::Kernel>, a: fantastic_kernel::declared::kernel::DeleteAgent) {
//! let _ = fantastic_kernel::lifecycle::delete_agent(&k, None, &a).await;
//! # }
//! ```
//!
//! ```compile_fail
//! # fn f(k: &fantastic_kernel::Kernel) {
//! let _ = k.load_records(Vec::new());
//! # }
//! ```
//!
//! The same shape through the public entry compiles. A whole-tree load with
//! unchecked `can` (`Kernel::load`, `Kernel::load_json`) exists for tests only
//! (`test-support`); the kernel's own bring-up is the only shipped path.
//!
//! ```
//! # async fn f(k: std::sync::Arc<fantastic_kernel::Kernel>, asker: fantastic_kernel::Asker) {
//! let _ack = k
//!     .call_for(
//!         &asker,
//!         fantastic_kernel::Item::new("kernel", serde_json::json!({"type": "delete_agent", "id": "x"})),
//!         |_settle| async {},
//!     )
//!     .await;
//! # }
//! ```

use crate::agent::{Agent, AgentId};
use crate::kernel::Kernel;
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// `n` bytes from the OS CSPRNG — the source class ids and secrets
/// should draw from. A failure is FATAL: there is
/// no second source, and a clock/pid mixer is not random at all.
pub(crate) fn os_random(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    fill_random(&mut buf);
    buf
}

/// Fill `buf` from the OS CSPRNG — the ONE randomness call of every crate,
/// the OS's own call ([`crate::sys`]). A failure is FATAL: there is no second
/// source.
pub fn fill_random(buf: &mut [u8]) {
    crate::sys::fill_random(buf);
}

/// Lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `n` CSPRNG bytes as lowercase hex.
#[must_use]
pub fn token_hex(n: usize) -> String {
    hex(&os_random(n))
}

/// Mint a fresh id from `handler_module` (`<bundle>.tools` →
/// `<bundle>_<hex6>`), where `bundle` is the SECOND-LAST
/// dotted segment of `handler_module`, whatever the last one is:
/// `a.b.tools` → `b_…`, `pkg.ts` → `pkg_…`. A dotless module is used whole.
pub fn mint_id(handler_module: &str) -> String {
    let parts: Vec<&str> = handler_module.split('.').collect();
    let bundle = if parts.len() > 1 {
        parts[parts.len() - 2]
    } else {
        handler_module
    };
    format!("{bundle}_{}", hex(&os_random(3)))
}

/// Mint a stable 32-hex-char (lowercase) kernel instance guid:
/// 16 OS-random bytes carrying
/// uuid4's version nibble and the RFC-4122 variant bits. Called once at boot
/// when the root record carries no `guid`; an explicit/existing guid wins.
pub fn mint_guid() -> String {
    let mut b = os_random(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    hex(&b)
}

/// The `can` lines of a record, judged at WRITE time against the legal shape
/// ([`crate::authz::parse_can`]). An absent `can` holds no line.
pub fn bad_can(meta: &Map<String, Value>) -> Option<String> {
    meta.get("can")
        .and_then(|v| crate::authz::parse_can(v).err())
}

/// What one `create` line's `what` says of field `field` of `bundle`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FieldRule {
    /// `"*"`: the creator sets it, or a line below narrows it.
    Free,
    /// A value: the field is set to it, whatever the creator or the bundle says.
    Forced(Value),
    /// The line does not name it.
    Unnamed,
}

/// Does `what` select `bundle` (by name, by a `"*"` key, or `what: "*"`)?
pub(crate) fn what_selects(what: &crate::authz::What, bundle: &str) -> bool {
    match what {
        crate::authz::What::All => true,
        crate::authz::What::Bundles(m) => m.contains_key(bundle) || m.contains_key("*"),
    }
}

/// The rule `what` gives `field` of `bundle`: the bundle's own entry first, then
/// the `"*"` bundle entry; within each, the field's own key, then the `"*"` key.
pub(crate) fn field_rule(what: &crate::authz::What, bundle: &str, field: &str) -> FieldRule {
    let crate::authz::What::Bundles(m) = what else {
        return FieldRule::Free;
    };
    for b in [bundle, "*"] {
        let Some(fields) = m.get(b) else { continue };
        for f in [field, "*"] {
            if let Some(v) = fields.get(f) {
                return if v.as_str() == Some("*") || f == "*" {
                    FieldRule::Free
                } else {
                    FieldRule::Forced(v.clone())
                };
            }
        }
    }
    FieldRule::Unnamed
}

/// The `create` lines of `holder` that cover creating `new_id` of `bundle` under
/// `parent`: a line on T covers every agent of T's tree, T included. The tree
/// and the `who` match are Cedar's ([`Kernel::who_lines`]).
pub(crate) fn matching_create_lines(
    kernel: &Kernel,
    holder: &AgentId,
    parent: &AgentId,
    bundle: &str,
    new_id: &str,
) -> Vec<(Vec<String>, crate::authz::What)> {
    kernel
        .who_lines(holder, parent, new_id)
        .into_iter()
        .filter_map(|l| match l.level {
            crate::authz::Level::Create { who, what } if what_selects(&what, bundle) => {
                Some((who, what))
            }
            _ => None,
        })
        .collect()
}

/// The id a create mints for `caller` under `parent`: when the first of the
/// caller's create lines covering the parent with `bundle` in `what` has a `who`
/// entry other than `*`, that entry's prefix plus `<hex6>` (`gbr_*` →
/// `gbr_<hex6>`; an entry with no `*` is the id itself); otherwise
/// [`mint_id`]. Either way the id is then checked against `who`.
fn mint_for(kernel: &Kernel, caller: &AgentId, parent: &AgentId, bundle: &str) -> String {
    let Some(a) = kernel.agents.get(caller).map(|e| Arc::clone(&e)) else {
        return mint_id(bundle);
    };
    let can = a
        .meta
        .read()
        .expect("meta lock poisoned")
        .get("can")
        .cloned()
        .unwrap_or(Value::Null);
    for l in crate::authz::solver::lines_of(&can) {
        let (crate::authz::Target::Id(t), crate::authz::Level::Create { who, what }) =
            (l.target, l.level)
        else {
            continue;
        };
        if !kernel.in_tree(parent, &AgentId::from(t.as_str())) || !what_selects(&what, bundle) {
            continue;
        }
        if let Some(w) = who.iter().find(|w| w.as_str() != "*") {
            return match w.strip_suffix('*') {
                Some(prefix) => format!("{prefix}{}", hex(&os_random(3))),
                None => w.clone(),
            };
        }
        return mint_id(bundle);
    }
    mint_id(bundle)
}

/// Rule 8 at a create by `caller`: every key of `meta` (bundle defaults included)
/// must be named by a matching line of the caller AND of every capping ancestor
/// (each ancestor whose tree does not hold `parent`), or be `can`. A caller whose
/// own tree holds `parent` names every field by position (no line to write). The values
/// those lines force are written over `meta`; two forced values that differ
/// refuse. Answers the forced values (a forced `can` was checked when its create
/// line was written, so the create does not check it again), or the refusal.
fn apply_create_lines(
    kernel: &Kernel,
    caller: &AgentId,
    parent: &AgentId,
    bundle: &str,
    new_id: &str,
    meta: &mut Map<String, Value>,
) -> Result<Map<String, Value>, Value> {
    let bad_field = |field: &str, why: String| {
        let mut r = crate::refusal::refusal(crate::refusal::BAD_ARG, why);
        crate::refusal::with(&mut r, "arg", json!(field));
        r
    };
    let mut holders = vec![caller.clone()];
    if let Some(c) = kernel.agents.get(caller).map(|e| Arc::clone(&e)) {
        holders.extend(
            kernel
                .ancestor_chain(&c)
                .into_iter()
                .filter(|a| !kernel.in_tree(parent, a)),
        );
    }
    let per: Vec<Vec<(Vec<String>, crate::authz::What)>> = holders
        .iter()
        .map(|h| matching_create_lines(kernel, h, parent, bundle, new_id))
        .collect();
    // forced values: from every matching line of the caller and the cap
    let mut forced: Map<String, Value> = Map::new();
    for lines in &per {
        for (_, what) in lines {
            let crate::authz::What::Bundles(m) = what else {
                continue;
            };
            for b in [bundle, "*"] {
                let Some(fields) = m.get(b) else { continue };
                for f in fields.keys().filter(|f| f.as_str() != "*") {
                    let FieldRule::Forced(v) = field_rule(what, bundle, f) else {
                        continue;
                    };
                    match forced.get(f) {
                        Some(have) if *have != v => {
                            return Err(bad_field(
                                f,
                                crate::refusal::text(
                                    "create_agent.forced_twice",
                                    &[("field", &fantastic_bundle::quote_str(f))],
                                ),
                            ));
                        }
                        Some(_) => {}
                        None => {
                            forced.insert(f.clone(), v);
                        }
                    }
                }
            }
        }
    }
    for (k, v) in &forced {
        meta.insert(k.clone(), v.clone());
    }
    // no field, no set: every key named by the caller's lines and the cap's; the
    // caller (holders[0]) in its own tree by position
    let own = kernel.in_tree(parent, caller);
    for k in meta.keys() {
        if k == "can" {
            continue;
        }
        let named = per.iter().enumerate().all(|(i, lines)| {
            (i == 0 && own)
                || lines
                    .iter()
                    .any(|(_, what)| field_rule(what, bundle, k) != FieldRule::Unnamed)
        });
        if !named {
            return Err(bad_field(
                k,
                crate::refusal::text(
                    "create_agent.field_unnamed",
                    &[
                        ("field", &fantastic_bundle::quote_str(k)),
                        ("bundle", &fantastic_bundle::quote_str(bundle)),
                    ],
                ),
            ));
        }
    }
    Ok(forced)
}

/// What [`Kernel::check_asker_create`] answers: the id the create is to carry,
/// and the values the asker's own lines force on it.
#[derive(Debug, Clone, PartialEq)]
pub struct AskerCreate {
    /// The new agent's id: the one asked for, or one minted from the asker's
    /// matching `who`.
    pub id: String,
    /// The values the asker's matching create lines (and their cap) force.
    pub forced: Map<String, Value>,
}

impl Kernel {
    /// THE ASKER CHECK of a verb that creates for its asker (rule 7: such a verb
    /// is ALSO checked as the asker; Q39). The verb's own agent sends the create
    /// as itself, so its lines write the child (its forced values, its `can`
    /// hand-outs); this checks, first, that the asker may make the same child:
    ///
    /// - the asker is the origin of the running dispatch ([`crate::send::origin_scope`]):
    ///   the operator passes; no origin scope at all is refused;
    /// - `record` is the child as asked: `handler_module`, `id` (minted from the
    ///   asker's `who` when absent), its fields, and the `can` lines the ASKER
    ///   supplied (lines the verb's agent adds are its own hand-outs, checked when
    ///   it sends the create);
    /// - the asker's lines (capped) allow creating that bundle and id under
    ///   `parent`, or the answer is the unknown answer for `parent`;
    /// - every field is named by the asker's matching lines and its cap (rule 8),
    ///   except the fields the running agent's own matching lines force: those are
    ///   the line's, and its writer handed them out (Q23);
    /// - a value the asker's lines force and the running agent's lines force
    ///   differently refuses (no child satisfies both);
    /// - every supplied `can` line is held by the asker's written lines (rule 7),
    ///   unless a line of either forces `can`.
    ///
    /// Answers the id and the asker's forced values, which the verb writes into
    /// the create it sends; or the refusal.
    pub fn check_asker_create(
        &self,
        parent: &AgentId,
        record: &Map<String, Value>,
    ) -> Result<AskerCreate, Value> {
        let supplied = record.get("id").and_then(Value::as_str).map(str::to_string);
        let Some(asker) = crate::send::origin_scope() else {
            // The plain answer on purpose (#1292): with no origin scope there is no asker
            // whose `can` lines could be listed.
            return Err(crate::refusal::unknown_agent(parent.as_str()));
        };
        let Some(p) = self.resolve_target(parent.as_str()) else {
            return Err(self.unknown_to(asker.as_ref(), parent.as_str()));
        };
        let bundle = record
            .get("handler_module")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(asker) = asker else {
            let id = supplied.unwrap_or_else(|| mint_id(&bundle));
            return Ok(AskerCreate {
                id,
                forced: Map::new(),
            });
        };
        let id = supplied.unwrap_or_else(|| mint_for(self, &asker, &p.id, &bundle));
        let act = crate::authz::solver::Act::Create {
            bundle: bundle.clone(),
            new_id: id.clone(),
        };
        if !bundle.is_empty() && self.bundles.get(&bundle).is_none() {
            return Err(not_installed(&bundle));
        }
        if bundle.is_empty() || !self.allowed(&asker, &act, &p) {
            return Err(create_denial(
                self,
                &asker,
                &p,
                parent.as_str(),
                &bundle,
                &id,
            ));
        }
        // the running agent's forced values: the line's, never the asker's to name
        let line_forced = match crate::send::current_sender() {
            Some(me) if me != asker => {
                let mut probe = Map::new();
                apply_create_lines(self, &me, &p.id, &bundle, &id, &mut probe).unwrap_or_default()
            }
            _ => Map::new(),
        };
        let mut meta: Map<String, Value> = record
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "id" | "handler_module" | "parent_id" | "type"))
            .filter(|(k, _)| !line_forced.contains_key(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let forced = apply_create_lines(self, &asker, &p.id, &bundle, &id, &mut meta)?;
        for (k, v) in &forced {
            if line_forced.get(k).is_some_and(|l| l != v) {
                let mut r = crate::refusal::refusal(
                    crate::refusal::BAD_ARG,
                    crate::refusal::text(
                        "create_agent.forced_asker",
                        &[("field", &fantastic_bundle::quote_str(k))],
                    ),
                );
                crate::refusal::with(&mut r, "arg", json!(k));
                return Err(r);
            }
        }
        if !forced.contains_key("can") && !line_forced.contains_key("can") {
            if let Some(can) = meta.get("can") {
                if let Some(why) = crate::authz::parse_can(can).err() {
                    return Err(crate::refusal::refusal(crate::refusal::INVALID_META, &why));
                }
                for line in crate::authz::solver::lines_of(can) {
                    crate::authz::glue::can_write_in_create(
                        self,
                        &asker,
                        &p.id,
                        &line,
                        &std::collections::HashSet::new(),
                    )?;
                }
            }
        }
        Ok(AskerCreate { id, forced })
    }
}

/// The values the create lines of a record's `can` hold (`create.what.{bundle}.{field}`)
/// read by that bundle's record: they are set on, and compared with, the records it makes.
pub(crate) fn read_create_lines(kernel: &Kernel, meta: &mut Map<String, Value>) {
    let Some(Value::Object(can)) = meta.get_mut("can") else {
        return;
    };
    let whats = can
        .values_mut()
        .filter_map(|line| line.get_mut("create")?.get_mut("what")?.as_object_mut());
    for (name, fields) in whats.flat_map(Map::iter_mut) {
        let (Some(bundle), Value::Object(set)) = (kernel.bundles.get(name), &*fields) else {
            continue;
        };
        if let Some(read) =
            crate::verbs::read_record(set, &crate::declared::record::RECORD, bundle.record())
        {
            *fields = Value::Object(read);
        }
    }
}

/// The refusal of a create of `bundle` as `id` under `parent` that `caller`'s
/// lines (capped) do not allow (`shown` is the address used for the parent).
/// Hidden parent: the unknown answer. Seen: `not_allowed` with `arg`
/// `handler_module` when no line of the caller creates that bundle there under
/// any `who`, else `id` (its lines make that bundle under other ids).
fn create_denial(
    kernel: &Kernel,
    caller: &AgentId,
    parent: &Agent,
    shown: &str,
    bundle: &str,
    id: &str,
) -> Value {
    use crate::authz::solver::Act;
    let repr = fantastic_bundle::quote_str;
    let bundle_held = !bundle.is_empty()
        && kernel.candidates_for(caller).whos.iter().any(|w| {
            let act = Act::Create {
                bundle: bundle.to_string(),
                new_id: crate::send::gate::sample_id(w),
            };
            kernel.allowed(caller, &act, parent)
        });
    if bundle_held {
        kernel.lacks(caller, &parent.id, shown, "id", || {
            crate::refusal::text(
                "gate.lacks.create_as",
                &[("bundle", &repr(bundle)), ("id", &repr(id))],
            )
        })
    } else {
        kernel.lacks(caller, &parent.id, shown, "handler_module", || {
            crate::refusal::text("gate.lacks.create", &[("bundle", &repr(bundle))])
        })
    }
}

/// The `not_installed` refusal of a create naming a bundle this kernel does not run.
fn not_installed(hm: &str) -> Value {
    let mut r = crate::refusal::refusal_hint(
        crate::refusal::BAD_ARG,
        crate::refusal::text(
            "create_agent.not_installed",
            &[("hm", &fantastic_bundle::quote_str(hm))],
        ),
        crate::refusal::text("create_agent.not_installed.hint", &[]),
    );
    crate::refusal::with(&mut r, "arg", json!("handler_module"));
    r
}

/// The `create_agent` body, for the kernel verb alone (crate-private): a bundle
/// that makes a child for its asker (a file bridge's view, `fork`)
/// calls the verb with [`Kernel::call_for`], which reads the
/// origin scope inside the kernel, so no bundle names the creator. `caller` is
/// the creator: `None` for the operator, which no line limits. `args` are the declared, typed arguments of `create_agent`; any field
/// beyond them is a field of the new agent's record, which its bundle's shared
/// entry checks.
///
/// With an agent caller, in order: the parent must exist; the id is minted (from
/// the caller's matching `who`, else the bundle's name) or taken as supplied;
/// the bundle must be installed (`not_installed` whatever the caller's lines, #1254;
/// a bare agent by an agent caller is the create line's); then
/// `allowed(caller, create{bundle, id}, parent)` must hold, or the answer is
/// [`create_denial`] (the unknown answer when the caller sees nothing there); then the lines' forced values are written over the bundle's and the
/// creator's, and every key that ends up set must be named by a matching line
/// of the caller and of every capping ancestor (rule 8); then every line of the
/// new `can` (the bundle's default lines included) must be held by the caller's
/// own written lines (rule 7), unless a line forced it.
///
/// Stages one agent (see [`create_agent`]): every check of a create, then wired in
/// and silent.
fn stage(
    kernel: &Arc<Kernel>,
    caller: Option<&AgentId>,
    args: crate::declared::kernel::CreateAgent,
    made: &std::collections::HashSet<String>,
) -> Result<Staged, Value> {
    let pid = args.parent_id.clone();
    let supplied_id = args.id.clone();
    // THE BUNDLE'S FIELDS go under the arguments' (`crate::inherit`).
    // `carried` is the call's `meta`: never read, never stored, only carried to the
    // parent's `agent_created` below.
    let (hm, mut meta, carried) = crate::inherit::create_args(&kernel.bundles, args);
    let hm = hm.as_str();
    let pid = pid.as_str();

    // `parent_id` NAMES THE OWNER. It is a real, REQUIRED argument — resolved
    // like a send target (the reserved `kernel` address included), never defaulted.
    let Some(parent) = kernel.resolve_target(pid) else {
        return Err(kernel.unknown_to(caller, pid));
    };
    let parent = &parent;

    // A supplied id — even "" — is the caller's choice and is validated as one
    // by the declaration; only an ABSENT id is minted.
    let id = match supplied_id {
        Some(v) => v,
        None => match caller {
            Some(c) => mint_for(kernel, c, &parent.id, hm),
            None => mint_id(hm),
        },
    };

    // THE HANDLER MUST BE INSTALLED (issue #642): an agent of a bundle this kernel
    // does not run would be created, and fail only when called. Checked BEFORE the
    // create line (#1254): the installed list is public (`reflect bundles=ids`), so
    // an uninstalled bundle answers `not_installed` whatever the caller's lines,
    // not a grant gap no grant would fix. A bare agent (no handler) by an agent
    // caller is still the create line's. The LOAD path still skips a record whose
    // bundle is another runtime's (weak-load semantics).
    if let (Some(c), true) = (caller, hm.is_empty()) {
        return Err(create_denial(kernel, c, parent, pid, hm, &id));
    }
    let bundle = match kernel.bundles.get(hm) {
        Some(b) => b,
        None => return Err(not_installed(hm)),
    };

    // THE CREATE LINE. An agent creates only what a line in its `can` (capped by
    // every ancestor) allows; anything else is `create_denial`.
    // A bare agent (no handler) is the operator's alone: the declaration requires a
    // handler, and no line covers bundle "".
    if let Some(c) = caller {
        let act = crate::authz::solver::Act::Create {
            bundle: hm.to_string(),
            new_id: id.clone(),
        };
        if hm.is_empty() || !kernel.allowed(c, &act, parent) {
            return Err(create_denial(kernel, c, parent, pid, hm, &id));
        }
    }

    // THE FIELDS AS THE RECORD TYPES THEM, before a line's value is set beside them; what
    // does not read is refused with the rest below.
    if let Some(read) =
        crate::verbs::read_record(&meta, &crate::declared::record::RECORD, bundle.record())
    {
        meta = read;
    }
    read_create_lines(kernel, &mut meta);

    // NO FIELD, NO SET (rule 8): the lines' forced values over the bundle's and the
    // creator's, and every key named by the caller's lines and the cap's.
    let mut can_forced = false;
    if let Some(c) = caller {
        can_forced =
            apply_create_lines(kernel, c, &parent.id, hm, &id, &mut meta)?.contains_key("can");
    }

    // WRITE-TIME VALIDATION, same gate as `update_agent` (py-canonical), so a
    // field has one answer at create and at update. Record is empty
    // at create: the merged view IS the patch. THE RECORD'S FIELDS and the
    // bundle's own check first: the target's bundle judges them through its
    // shared entry (the declared shape of `can` included); the kernel only routes
    // the refusal. Then the `can` lines against the legal shape.
    let mut meta = bundle.check_write("create_agent", &meta, &Map::new(), None)?;
    if let Some(why) = bad_can(&meta) {
        return Err(crate::refusal::refusal(crate::refusal::INVALID_META, &why));
    }
    // RULE 7: the new agent's first `can` (the creator's and the bundle's default
    // lines alike) holds only what the creator's own written lines hold, cap
    // included. A `can` a create line forces was checked when that line was
    // written, and is not checked again as the creator's hand-out.
    if let (Some(c), false) = (caller, can_forced) {
        if let Some(can) = meta.get("can") {
            for line in crate::authz::solver::lines_of(can) {
                crate::authz::glue::can_write_in_create(kernel, c, &parent.id, &line, made)?;
            }
        }
    }
    // LIVE AT BIRTH (#918): every line of the new agent, forced ones included, is
    // live under its parent — what a load would refuse is never written. An agent's
    // create with a dead line is refused; the operator stays ungated, and the new
    // agent is born without its lines over the parent's cap (trimmed as a narrowed
    // line trims).
    if let Some(can) = meta.get("can").cloned() {
        if caller.is_some() {
            if let Err(why) =
                crate::authz::glue::check_live(kernel, &id, Some(&parent.id), &can, Some(made))
            {
                let mut r = crate::refusal::refusal(crate::refusal::NOT_ALLOWED, why);
                crate::refusal::with(&mut r, "arg", json!("can"));
                return Err(r);
            }
        } else {
            meta.insert(
                "can".to_string(),
                crate::authz::glue::within_cap(kernel, &id, Some(&parent.id), &can, None),
            );
        }
    }

    // An id BECOMES A DIRECTORY, so it must be one safe segment. Enforced at
    // the mint, so every consumer inherits it rather than each remembering.
    // The id's shape is the declaration's (`CreateAgent.id`); `kernel` is the operator's.
    if id == crate::refusal::RESERVED_ID {
        return Err(crate::refusal::bad(
            "create_agent",
            "id",
            &crate::refusal::text(
                "create_agent.id.want",
                &[(
                    "reserved",
                    &fantastic_bundle::quote_str(crate::refusal::RESERVED_ID),
                )],
            ),
        ));
    }
    if kernel.agents.contains_key(&AgentId::from(id.as_str())) {
        let mut r = crate::refusal::refusal(
            crate::refusal::EXISTS,
            crate::refusal::text(
                "create_agent.exists",
                &[("id", &fantastic_bundle::quote_str(&id))],
            ),
        );
        crate::refusal::with(
            &mut r,
            "hint",
            json!(crate::refusal::text("create_agent.exists.hint", &[])),
        );
        crate::refusal::with(&mut r, "id", json!(id));
        return Err(r);
    }

    // In Disk mode the agent's `root_path` is also where bundles can
    // write sidecar files (chat history, schedules, etc.). In
    // InMemory mode the path is composed but never read — bundles
    // that try to write a sidecar there will surface the fs error
    // themselves.
    let root_path = kernel.children_dir_of(parent).join(&id);
    let new_agent = Agent::new(
        AgentId::from(id.as_str()),
        Some(hm.to_string()),
        Some(parent.id.clone()),
        meta,
        root_path,
        false,
    );
    // Wire into kernel + parent FIRST, then persist. Order matters now that
    // persistence routes THROUGH a discovered `file_bridge` provider (a child of
    // root): a freshly-created store must already be a registered child so it can
    // persist its OWN record through itself (find_store sees it). No-ops in
    // InMemory mode or when no provider is wired (RAM — see `persistence::persist`).
    kernel.register(Arc::clone(&new_agent));
    parent.add_child(Arc::clone(&new_agent));

    Ok(Staged {
        agent: new_agent,
        parent: Arc::clone(parent),
        carried,
    })
}

/// An agent a call has checked and wired into the tree, not yet announced.
struct Staged {
    agent: Arc<Agent>,
    parent: Arc<Agent>,
    carried: Option<Map<String, Value>>,
}

/// One entry of `agents`, typed: `under` is the id of the entry above it, `None`
/// when its parent is the call's own new agent.
struct Entry {
    args: crate::declared::kernel::CreateAgent,
    under: Option<String>,
}

/// The entries of `agents` (nested ones after the entry they sit under), each
/// parsed as a `create_agent` of its own, so the declaration judges it as it judges
/// a call. Every entry names a string `id`; ids are unique within the call.
fn flatten_entries(
    entries: Vec<Map<String, Value>>,
    under: Option<&str>,
    out: &mut Vec<Entry>,
) -> Result<(), Value> {
    for mut entry in entries {
        let want = || {
            crate::refusal::bad(
                "create_agent",
                "agents",
                &crate::refusal::text("create_agent.entry.want", &[]),
            )
        };
        if entry.contains_key("parent_id") || !entry.get("id").is_some_and(Value::is_string) {
            return Err(want());
        }
        entry.insert("type".to_string(), json!("create_agent"));
        entry.insert("parent_id".to_string(), json!(under.unwrap_or("_")));
        let crate::declared::kernel::Call::CreateAgent(mut args) =
            crate::declared::kernel::Call::parse("kernel", &Value::Object(entry))?
        else {
            return Err(want());
        };
        let nested = args.agents.take().unwrap_or_default();
        let id = args.id.clone().unwrap_or_default();
        if out
            .iter()
            .any(|e| e.args.id.as_deref() == Some(id.as_str()))
        {
            return Err(crate::refusal::bad(
                "create_agent",
                "agents",
                &crate::refusal::text(
                    "create_agent.entry.dup",
                    &[("id", &fantastic_bundle::quote_str(&id))],
                ),
            ));
        }
        out.push(Entry {
            args,
            under: under.map(str::to_string),
        });
        flatten_entries(nested, Some(&id), out)?;
    }
    Ok(())
}

/// Unwire staged agents, last first: no event was published and nothing booted.
fn unstage(kernel: &Kernel, staged: &[Staged]) {
    for s in staged.iter().rev() {
        s.parent.remove_child(&s.agent.id);
        kernel.unregister(&s.agent.id);
    }
}

/// The `create_agent` body, for the kernel verb alone (crate-private). With an
/// agent caller each agent made is checked by [`stage`]; `caller` is `None` for
/// the operator, which no line limits.
///
/// `args.agents` makes more agents in the same call, each a child of the new agent
/// (an entry's own `agents` nest). Every agent is first STAGED — checked as a create
/// of its own, in order, with the creator's lines, then wired into the tree but
/// silent — and only when all of them are staged do the `added` events and boots run;
/// a refusal of any one unwires the staged ones and makes nothing. A `can` line given
/// in the call reaches, besides what the creator holds, the ids the call makes.
pub(crate) async fn create_agent(
    kernel: &Arc<Kernel>,
    caller: Option<&AgentId>,
    mut args: crate::declared::kernel::CreateAgent,
) -> Value {
    let mut entries = Vec::new();
    if let Err(refused) =
        flatten_entries(args.agents.take().unwrap_or_default(), None, &mut entries)
    {
        return refused;
    }
    // the ids this call makes, for the lines it carries
    let mut ids: std::collections::HashSet<String> =
        entries.iter().filter_map(|e| e.args.id.clone()).collect();
    let mut staged: Vec<Staged> = Vec::new();
    let top = match stage(kernel, caller, args, &ids) {
        Ok(s) => s,
        Err(refused) => return refused,
    };
    let top_id = top.agent.id.0.clone();
    if ids.contains(&top_id) {
        unstage(kernel, &[top]);
        return crate::refusal::bad(
            "create_agent",
            "agents",
            &crate::refusal::text(
                "create_agent.entry.dup",
                &[("id", &fantastic_bundle::quote_str(&top_id))],
            ),
        );
    }
    staged.push(top);
    ids.insert(top_id.clone());
    for mut e in entries {
        e.args.parent_id = e.under.unwrap_or_else(|| top_id.clone());
        let own = e.args.id.clone().unwrap_or_default();
        let mut made = ids.clone();
        made.remove(&own);
        match stage(kernel, caller, e.args, &made) {
            Ok(s) => staged.push(s),
            Err(refused) => {
                unstage(kernel, &staged);
                return refused;
            }
        }
    }
    for s in &staged {
        let why = match &s.agent.handler_module {
            Some(hm) => misplaced(kernel, hm, s.agent.record().meta).await,
            None => None,
        };
        if let Some(why) = why {
            unstage(kernel, &staged);
            return crate::refusal::refusal(crate::refusal::INVALID_META, why);
        }
    }
    let mut reply = Value::Null;
    for (i, s) in staged.into_iter().enumerate() {
        let rec = announce(kernel, s).await;
        if i == 0 {
            reply = rec;
        }
    }
    reply
}

/// What the bundle `hm` finds wrong with the fields `meta` where this kernel stands
/// ([`crate::bundle::Handler::validate_in`]). It may look at the disk, so it runs off the
/// threads the agents share.
pub(crate) async fn misplaced(
    kernel: &Arc<Kernel>,
    hm: &str,
    meta: Map<String, Value>,
) -> Option<String> {
    let bundle = kernel.bundles.get(hm)?;
    let k = Arc::clone(kernel);
    let judged = tokio::task::spawn_blocking(move || bundle.validate_in(&k, &meta)).await;
    judged.unwrap_or_else(|e| Some(e.to_string()))
}

/// The rest of a create: the `added` event, the boot, the parent's `agent_created`.
/// Answers the new record.
async fn announce(kernel: &Arc<Kernel>, staged: Staged) -> Value {
    let Staged {
        agent: new_agent,
        parent,
        carried,
    } = staged;
    let parent = &parent;
    // NO INLINE PERSIST. The record reaches disk through the ROOT LOADER's
    // `persist_writer`, which consumes the `added` event published below and
    // debounces it. A kernel with no loader booted (or no store
    // wired) keeps the record in RAM, which is the auto-flush law.

    // LIFECYCLE SHAPE: `{agent_id, kind, …}` like every other state
    // event, so one subscriber reads one shape. `created` with a `handler_module`
    // was a rust-only kind nothing else answers; `name` is what a view renders.
    let event = json!({
        "agent_id": new_agent.id.0,
        "kind": "added",
        "name": new_agent.name_or_id(),
        "parent_id": parent.id.0,
    });
    kernel.publish_state(event);

    let created = new_agent.record();
    let rec_value = crate::jsonsafe::record_value(&created);
    // BOOT — kernel bookkeeping: the kernel initializing the child it was told to
    // make, not the parent reaching out. The child's handler runs directly
    // ([`Kernel::announce`]), as the child, never through a gated send. Once
    // loaded, a bundle is an agent like any other: its origin is the child ITSELF,
    // as at every later boot (a restart, a reload), so its hook has the same
    // authority whenever it runs — its own lines, never its creator's. Failures
    // are logged but don't abort the create.
    //
    // Wrap in Box::pin because boot may call create_agent recursively (a boot
    // hook may create a child agent); the resulting async future is recursive
    // and Rust requires explicit indirection.
    let boot = Box::pin(kernel.announce(&new_agent, json!({"type": "boot"}))).await;
    let new_id = new_agent.id.clone();
    // BRANCH ON THE OUTCOME STATUS, not on the reply shape. A handler that
    // RAISED settles `failed` and is the one case that is logged,
    // with the result's text. A boot that merely answered `{error:…}`
    // (`errored`) or completed prints nothing — no WARN for every refusal.
    if let Some(boot) = boot.filter(|b| b.status == crate::outcome::Status::Failed) {
        crate::elog!("  [create_agent] {} boot failed: {}", new_id.0, boot.result);
    }
    // Lifecycle event on the PARENT's inbox, not the root's: whoever watches an
    // agent for new children still sees them arrive. Kernel bookkeeping too —
    // put on the parent's inbox and mirrored to its watchers directly (the
    // fanout), never a gated emit. EACH RECEIVER gets the new record cut
    // to what it holds on the new agent (rule 9, the reflect cut): the parent
    // holds it whole (its own tree), a watcher of the parent only its identity
    // and the fields it holds `update` on, a watcher that holds nothing on it no
    // event. A receiver the kernel cannot place (a watcher that is no agent, the
    // state stream) gets the identity keys only. Every receiver gets the call's
    // `meta` as given (`null` when absent): the parent's to read.
    let carried = carried.map_or(Value::Null, Value::Object);
    let identity = Kernel::identity_record(created.clone());
    let event = |rec: crate::agent::AgentRecord| {
        crate::inbox::InboxItem::text(crate::jsonsafe::obj([
            ("type", Value::from("agent_created")),
            ("id", Value::from(new_id.0.clone())),
            ("agent", crate::jsonsafe::record_value(&rec)),
            ("meta", carried.clone()),
        ]))
    };
    kernel
        .fanout_each(
            parent,
            "emit",
            event(identity.clone()),
            |r| match kernel.record_cut_for(Some(r), &new_agent, created.clone()) {
                None => crate::send::Cut::Skip,
                Some(cut) if cut == identity => crate::send::Cut::Same,
                Some(cut) => crate::send::Cut::Own(event(cut)),
            },
            crate::send::current_sender().as_ref(),
        )
        .await;
    rec_value
}

/// DFS through `target`'s subtree looking for the first agent (including
/// `target` itself) whose `delete_lock` meta is true. Returns the locked
/// agent's id, or `None` if the whole subtree is clear.
fn find_locked_descendant(kernel: &Kernel, target: &Arc<Agent>) -> Option<AgentId> {
    if target.is_delete_locked() {
        return Some(target.id.clone());
    }
    for cid in target.child_ids() {
        if let Some(child) = kernel.agents.get(&cid).map(|e| Arc::clone(&e)) {
            if let Some(blocker) = find_locked_descendant(kernel, &child) {
                return Some(blocker);
            }
        }
    }
    None
}

const KEEP_MEMORY_KEY: &str = "lifecycle.keep_memory";

/// The ids of the delete in flight that asked to keep their persisted memory.
#[derive(Default)]
pub struct KeepMemory(std::sync::Mutex<std::collections::HashSet<AgentId>>);

/// True while `id` is being deleted by a `delete_agent keep_memory:true`: the
/// `on_delete` hook of a memory-owning bundle then leaves its store rows.
#[must_use]
pub fn keep_memory(kernel: &Kernel, id: &AgentId) -> bool {
    kernel
        .extension::<KeepMemory>(KEEP_MEMORY_KEY)
        .0
        .lock()
        .expect("keep_memory poisoned")
        .contains(id)
}

const DELETED_KEY: &str = "lifecycle.deleted";

/// The ids deleted in this process (#1266).
#[derive(Default)]
pub struct Deleted(std::sync::Mutex<std::collections::HashSet<AgentId>>);

/// True once `id` was deleted in this process and nothing was created under it
/// since: a memory store refuses its writes. A pass of a deleted agent can still
/// be running (the delete never waits for it), and a write it sent before the
/// delete can reach the store after the purge; refused, its text never lands. The
/// mark is RAM only: a late write cannot outlive the process that sent it.
#[must_use]
pub fn deleted(kernel: &Kernel, id: &AgentId) -> bool {
    kernel
        .extension::<Deleted>(DELETED_KEY)
        .0
        .lock()
        .expect("deleted poisoned")
        .contains(id)
}

/// An agent registered under `id` is not deleted ([`deleted`]).
pub(crate) fn undelete(kernel: &Kernel, id: &AgentId) {
    kernel
        .extension::<Deleted>(DELETED_KEY)
        .0
        .lock()
        .expect("deleted poisoned")
        .remove(id);
}

/// Implementation of the `delete_agent` system verb. `caller` is the deleter:
/// `None` for the operator. An agent deletes an agent only when its lines
/// (capped) allow `delete` on that agent — a `create` line selecting it; the
/// agent's whole subtree goes with it. A bare agent is deleted by the operator
/// only (no line covers bundle ""). Refused, the answer carries `deleted:false`:
/// `not_allowed` naming `delete` when the caller sees the target, else the unknown
/// answer, the same bytes as a missing id. Deleted, the target's PARENT gets
/// `{type:"agent_deleted", id, meta}` (the call's `meta`, `null` when absent).
pub(crate) async fn delete_agent(
    kernel: &Arc<Kernel>,
    caller: Option<&AgentId>,
    args: &crate::declared::kernel::DeleteAgent,
) -> Value {
    let id_str = args.id.as_str();
    let id = AgentId::from(id_str);
    // THE ONE REFUSAL SHAPE, py-canonical: a code to branch on and `deleted:false`
    // so a caller reading that field is not told a typo succeeded.
    let unknown = || {
        let mut r = kernel.unknown_to(caller, id_str);
        crate::refusal::with(&mut r, "deleted", json!(false));
        r
    };
    let Some(target) = kernel.agents.get(&id).map(|e| Arc::clone(&e)) else {
        return unknown();
    };
    if let Some(c) = caller {
        if !kernel.allowed(c, &crate::authz::solver::Act::Delete, &target) {
            // seen: `not_allowed` naming the `delete` level; hidden: unknown
            let mut r = if kernel.in_tree(c, &target.id)
                && kernel.held(c, &target.id) != crate::send::gate::Held::Nothing
            {
                crate::refusal::not_allowed(
                    "delete",
                    crate::refusal::text(
                        "delete_agent.self",
                        &[
                            ("id", &fantastic_bundle::quote_str(id_str)),
                            ("caller", &fantastic_bundle::quote_str(c.as_str())),
                        ],
                    ),
                    crate::refusal::text("delete_agent.self.hint", &[]),
                )
            } else {
                kernel.lacks(c, &target.id, id_str, "delete", || {
                    crate::refusal::text("gate.lacks.delete", &[])
                })
            };
            crate::refusal::with(&mut r, "deleted", json!(false));
            return r;
        }
    }
    // THE ROOT IS NOT DELETABLE. It owns the persistence surface and answers
    // every kernel verb, so cascading it empties the kernel and leaves a process
    // with no control surface at all — `{"deleted": true}` and an empty tree.
    // THE PROSE, verbatim (`<id>` raw, no repr
    // quoting) — key order `error, reason, arg, id, deleted` (`arg`/`id`/
    // `deleted` are the extras, in the order the call names them).
    if target.parent_id.is_none() {
        let mut r = crate::refusal::refusal(
            crate::refusal::BAD_ARG,
            crate::refusal::text("delete_agent.root", &[("id", id_str)]),
        );
        crate::refusal::with(&mut r, "arg", json!("id"));
        crate::refusal::with(&mut r, "id", json!(id_str));
        crate::refusal::with(&mut r, "deleted", json!(false));
        return r;
    }
    // Refuse the cascade if ANY agent in the subtree (including the
    // target itself) carries `delete_lock=true`. Walking the subtree
    // finds the blocker — without this, the
    // caller learns "delete refused" but not which descendant blocks
    // them. Returns the first locked id so the caller can clear it
    // (`update_agent id=<blocker> delete_lock=null`) before retrying.
    if let Some(blocker) = find_locked_descendant(kernel, &target) {
        // THE ONE REFUSAL SHAPE, never a bare `locked: true` flag without a
        // `reason`. THE PROSE, verbatim (both ids `quote_str`-quoted); key
        // order `error, reason, hint, blocked_by, id`.
        let mut r = crate::refusal::refusal_hint(
            crate::refusal::LOCKED,
            crate::refusal::text(
                "delete_agent.locked",
                &[
                    ("id", &fantastic_bundle::quote_str(&id.0)),
                    ("blocker", &fantastic_bundle::quote_str(&blocker.0)),
                ],
            ),
            crate::refusal::text("delete_agent.locked.hint", &[]),
        );
        crate::refusal::with(&mut r, "blocked_by", json!(blocker.0));
        crate::refusal::with(&mut r, "id", json!(id.0));
        return r;
    }
    // THE PARENT'S EVENT is decided BEFORE the cascade, while the target still
    // stands: its parent, and which receivers (the parent, each agent watching it)
    // hold anything on the target (rule 9, the reflect cut, as for
    // `agent_created`); a receiver that holds nothing on it gets no event.
    let parent = target
        .parent_id
        .as_ref()
        .and_then(|p| kernel.agents.get(p).map(|e| Arc::clone(&e)));
    let mut told: std::collections::HashSet<AgentId> = std::collections::HashSet::new();
    if let Some(p) = &parent {
        let rec = target.record();
        let mut receivers = vec![p.id.clone()];
        receivers.extend(p.watchers().iter().map(|w| w.id.clone()));
        for r in receivers {
            if kernel
                .record_cut_for(Some(&r), &target, rec.clone())
                .is_some()
            {
                told.insert(r);
            }
        }
    }
    let mut gone = Vec::new();
    subtree_ids(kernel, &target, &mut gone);
    // `keep_memory:true` (only the literal) tells every `on_delete` hook of this
    // subtree to leave the agent's persisted memory alone. The hook has no
    // payload, so the flag rides kernel state, set for this one delete.
    let keep = args.keep_memory == Some(true);
    let kept = kernel.extension::<KeepMemory>(KEEP_MEMORY_KEY);
    if keep {
        kept.0
            .lock()
            .expect("keep_memory poisoned")
            .extend(gone.iter().cloned());
    }
    // MARKED BEFORE ANY HOOK RUNS (#1266): the purge an `on_delete` hook starts
    // reaches the store after the mark, so a write handled after the purge is refused
    kernel
        .extension::<Deleted>(DELETED_KEY)
        .0
        .lock()
        .expect("deleted poisoned")
        .extend(gone.iter().cloned());
    // THE LINES GO FIRST, so the records that held them are queued for the disk before any
    // folder of the subtree is; and once more after, for a line written while the hooks ran
    drop_lines_on(kernel, &gone);
    cascade_delete(kernel, &target).await;
    drop_lines_on(kernel, &gone);
    if keep {
        let mut set = kept.0.lock().expect("keep_memory poisoned");
        for g in &gone {
            set.remove(g);
        }
    }
    // The deleted ids' lines stay: other agents' lines on an id reach whoever is
    // created under it next (ids may be reused).
    // `agent_deleted` on the PARENT's inbox, as `agent_created` and
    // `agent_updated`: kernel bookkeeping, fanned out to the parent and its
    // watchers (never the root's, never a gated emit). It carries no record, so a
    // receiver the kernel cannot place gets the same payload; a placed receiver
    // that held nothing on the target gets nothing. `meta` is the call's, as
    // given (`null` when absent).
    if let Some(p) = &parent {
        let carried = args.meta.clone().map_or(Value::Null, Value::Object);
        let event = || {
            crate::inbox::InboxItem::text(crate::jsonsafe::obj([
                ("type", Value::from("agent_deleted")),
                ("id", Value::from(id.0.clone())),
                ("meta", carried.clone()),
            ]))
        };
        kernel
            .fanout_each(
                p,
                "emit",
                event(),
                |r| {
                    if told.contains(r) {
                        crate::send::Cut::Same
                    } else {
                        crate::send::Cut::Skip
                    }
                },
                crate::send::current_sender().as_ref(),
            )
            .await;
    }
    json!({ "deleted": true, "id": id.0 })
}

/// NO LINE OUTLIVES ITS TARGET (#918): every line naming a deleted id goes from
/// the record that holds it (the kernel's own edit), so an id made again later
/// inherits no old line. The lines a create line forces too: the agents it makes would
/// be given them. Deepest holders first: a create line stands only while its parent's
/// forces the same values, so the parent's changes after it.
fn drop_lines_on(kernel: &Kernel, gone: &[AgentId]) {
    let mut holders = kernel.line_holders(gone);
    holders.sort_by_cached_key(|h| {
        let a = kernel.agents.get(h).map(|e| Arc::clone(&e));
        std::cmp::Reverse(a.map_or(0, |a| kernel.ancestor_chain(&a).len()))
    });
    for holder in holders {
        if gone.contains(&holder) {
            continue;
        }
        let dropped = kernel.edit_can(&holder, |can, _| Ok(take_lines_on(can, gone)));
        if let Err(e) = dropped {
            crate::elog!(
                "  [delete_agent] the lines of {} on a deleted agent stay: {e}",
                holder.0
            );
        }
    }
}

/// Take the lines on `gone` out of `can` and out of every `can` its create lines force.
/// Whether any went.
fn take_lines_on(can: &mut Map<String, Value>, gone: &[AgentId]) -> bool {
    let before = can.len();
    can.retain(|t, _| !gone.iter().any(|g| g.as_str() == t));
    let mut took = can.len() != before;
    for entry in can.values_mut() {
        let what = entry.pointer_mut("/create/what");
        for fields in what
            .and_then(Value::as_object_mut)
            .into_iter()
            .flat_map(Map::values_mut)
        {
            if let Some(Value::Object(forced)) = fields.get_mut("can") {
                took |= take_lines_on(forced, gone);
            }
        }
    }
    took
}

fn subtree_ids(kernel: &Arc<Kernel>, agent: &Arc<Agent>, out: &mut Vec<AgentId>) {
    out.push(agent.id.clone());
    for cid in agent.child_ids() {
        if let Some(c) = kernel.agents.get(&cid).map(|e| Arc::clone(&e)) {
            subtree_ids(kernel, &c, out);
        }
    }
}

/// Depth-first delete: each leaf's `on_delete` hook fires before its
/// parent's; the agent unregisters from `kernel.agents` and parent's
/// `children` map only AFTER its hook completes successfully.
pub(crate) async fn cascade_delete(kernel: &Arc<Kernel>, target: &Arc<Agent>) {
    // Snapshot children first (since we mutate during iteration).
    let child_ids = target.child_ids();
    for cid in child_ids {
        if let Some(child) = kernel.agents.get(&cid).map(|e| Arc::clone(&e)) {
            Box::pin(cascade_delete(kernel, &child)).await;
        }
    }
    // on_delete hook. The exact log line
    // (`  [cascade] <id> bundle on_delete raised: <e>`) — a
    // hook that raises is logged and the cascade still continues; delete is
    // not refusable. The hook is the agent's own code, so the kernel runs it AS
    // THE AGENT (its own id is the sender), whoever asked for the delete — like
    // `on_cancel`.
    if let Some(hm) = target.handler_module.as_deref() {
        if let Some(bundle) = kernel.bundles.get(hm) {
            let hook = bundle.on_delete(&target.id, kernel);
            if let Err(e) = crate::send::as_agent(&target.id, hook).await {
                crate::elog!("  [cascade] {} bundle on_delete raised: {e}", target.id.0);
            }
        }
    }
    // Detach from parent's children map.
    if let Some(parent_id) = target.parent_id.as_ref() {
        if let Some(parent) = kernel.agents.get(parent_id).map(|e| Arc::clone(&e)) {
            parent.remove_child(&target.id);
        }
    }
    // Unregister + drop inbox.
    kernel.unregister(&target.id);
    // Disk cleanup THROUGH the named provider (its recursive `delete`
    // verb) — the substrate owns no `fs` surface here. No-op without a wired
    // provider or in InMemory mode (the dir, if any, was never ours to remove).
    // NO INLINE FORGET: the `removed` event below is what the root loader's
    // `persist_writer` turns into the provider's recursive `delete`.
    let event = json!({
        "agent_id": target.id.0,
        "kind": "removed",
        "name": target.name_or_id(),
    });
    kernel.publish_state(event);
}

#[cfg(test)]
mod tests;
