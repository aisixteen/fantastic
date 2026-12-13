//! COMPILED GRANTS (#851): Cedar stays the source of truth, and its answers are
//! compiled into an immutable table on every tree or `can` change, so a call
//! never runs Cedar.
//!
//! - **The table.** One [`Slot`] per local agent (a resource), replaced whole
//!   (one `Arc`) whenever anything it holds changes: its [`Node`] (the ancestor
//!   chain, for the O(1)-depth position check) and, per principal whose lines
//!   reach it, that principal's CAPPED answers ([`Entry`]: the principal's
//!   lines and every ancestor whose tree does not hold the resource). A reader
//!   takes one slot and so sees one version of that resource.
//! - **The exactness rule.** The generated policies test `context.verb` and
//!   `context.field` only with `[literal,…].contains(..)`, and the forbids name
//!   only [`STRUCTURE`]. So for a verb or field no line on the principal's chain
//!   names, every decision equals the decision for [`PROBE`]: an [`Answers`]
//!   keeps the named literals that differ from the `PROBE` answer and gives the
//!   `PROBE` answer for any other value. The differential unit
//!   (`compiled/tests.rs`) pins it against direct Cedar.
//! - **What is not compiled.** A create with a real new id (an arbitrary id
//!   against `like` patterns cannot be enumerated) and the writer checks'
//!   written and wide bases run Cedar directly, cold, under the writer lock;
//!   nothing they decide is kept.
//! - **Recompile, incrementally, under one writer lock, before the change
//!   returns** (a writer reads its own write). A `can` is written under that
//!   same lock and recompiled before it is let go
//!   ([`Kernel::grants_write_can`], #1066), so a compile never reads a `can`
//!   that moves under it and the view ends at the last `can` written. A fresh register compiles the
//!   entries of the principals whose lines reach the new agent, and the new
//!   agent's own lines; an unregister drops its slot and its entries; a `can`
//!   change recompiles that principal and every principal below it (their caps
//!   and probe literals read its lines). A change that moves a chain (a
//!   replacing register, a parent arriving after its children, an unregister
//!   that leaves children behind) rebuilds the whole table: cold.

use super::line::Target;
use super::solver::{Act, Basis, Cedar, Sets, Slot as Every, STRUCTURE};
use crate::agent::{Agent, AgentId};
use crate::kernel::Kernel;
use crate::send::gate::{sample_id, Candidates, Held, PROBE};
use cedar_policy::{Entities, Entity};
use dashmap::DashMap;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// One local agent's place in the tree, as Cedar sees it.
pub(crate) struct Node {
    /// Its ancestors, root-ward (the parent first). A chain ends at the root, at
    /// a remote agent, or at a missing parent (its id still an ancestor).
    pub(crate) chain: Box<[AgentId]>,
    /// The agents that CAP it, root-ward: the gate's ancestor walk
    /// ([`Kernel::ancestor_chain`]), which goes on through a remote ancestor to
    /// its parents where [`Self::chain`] (Cedar's closure) ends.
    cap: Box<[AgentId]>,
    /// The Cedar entity: `Agent in [every ancestor] {id, bundle, parent?}`.
    entity: Entity,
}

/// The answers for one slot's values: the named values whose answer differs
/// from the answer for any value no line names ([`PROBE`]'s).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Answers {
    named: HashMap<Box<str>, bool>,
    other: bool,
}

impl Answers {
    /// The answer for `v`.
    pub(crate) fn get(&self, v: &str) -> bool {
        self.named.get(v).copied().unwrap_or(self.other)
    }

    fn any(&self) -> bool {
        self.other || self.named.values().any(|b| *b)
    }
}

/// One principal's capped answers on one resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// `call` of a verb.
    pub(crate) call: Answers,
    /// `update` of a field.
    pub(crate) update: Answers,
    /// Every verb (a `*` verb slot).
    pub(crate) call_all: bool,
    /// Every field (a `*` field slot).
    pub(crate) update_all: bool,
    /// `delete`.
    pub(crate) delete: bool,
    /// The highest level held ([`Kernel::held`]).
    pub(crate) held: Held,
}

/// One resource's compiled grants: replaced whole on every change that
/// touches it.
pub(crate) struct Slot {
    /// Its place in the tree.
    pub(crate) node: Arc<Node>,
    /// Per principal whose lines reach it and hold anything: the capped answers.
    pub(crate) by: HashMap<AgentId, Arc<Entry>>,
}

/// The compiled grants the kernel keeps beside its agents.
pub(crate) struct Compiled {
    /// THE TABLE, per resource: read by every call, written only under [`Self::w`].
    slots: DashMap<AgentId, Arc<Slot>>,
    /// The writer state: the Cedar sets, the reach index. One lock for every
    /// compile and every cold direct check.
    w: Mutex<Compiler>,
}

impl Compiled {
    pub(crate) fn new() -> Self {
        Self {
            slots: DashMap::new(),
            w: Mutex::new(Compiler::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Compiler> {
        self.w.lock().expect("grants writer poisoned")
    }
}

/// A slot being rebuilt before it is published.
struct Draft {
    node: Arc<Node>,
    by: HashMap<AgentId, Arc<Entry>>,
}

/// The slots one change rebuilds, published together at its end.
type Stage = HashMap<AgentId, Draft>;

/// The writer state.
struct Compiler {
    cedar: Cedar,
    /// Per local agent: its node (the same `Arc` its slot holds).
    nodes: HashMap<AgentId, Arc<Node>>,
    /// Per parent id (registered or not): the registered agents naming it.
    kids: HashMap<AgentId, HashSet<AgentId>>,
    /// Per principal holding lines: its sets, from its live `can`.
    sets: HashMap<AgentId, Arc<Sets>>,
    /// Per principal: the probe literals of its own and its ancestors' lines.
    cands: HashMap<AgentId, Arc<Candidates>>,
    /// Per principal: the resources its lines reach (where it may hold entries).
    reach: HashMap<AgentId, HashSet<AgentId>>,
    /// Per literal line target: the principals naming it.
    by_target: HashMap<AgentId, HashSet<AgentId>>,
}

/// The basis a capping ancestor is checked on when the caller is checked on
/// `basis`: its whole set, or its tree-wide lines for [`Basis::Wide`].
fn cap_basis(basis: Basis) -> Basis {
    match basis {
        Basis::Wide => Basis::Wide,
        Basis::Whole | Basis::Written => Basis::Whole,
    }
}

/// `a`'s live `can` (`Null` when absent).
fn live_can(a: &Agent) -> Value {
    a.meta
        .read()
        .expect("meta lock poisoned")
        .get("can")
        .cloned()
        .unwrap_or(Value::Null)
}

/// `a`'s ancestors, root-ward, read off the live tree: the walk ends at the
/// root, at a remote agent (its id kept) or at a missing parent (its id kept);
/// a loop ends it before the repeat.
fn grant_chain(k: &Kernel, a: &Agent) -> Vec<AgentId> {
    let mut chain: Vec<AgentId> = Vec::new();
    let mut next = a.parent_id.clone();
    while let Some(pid) = next {
        if pid == a.id || chain.contains(&pid) {
            break;
        }
        let Some(p) = k.agents.get(&pid).map(|e| Arc::clone(&e)) else {
            chain.push(pid);
            break;
        };
        chain.push(pid);
        if p.is_remote() {
            break;
        }
        next = p.parent_id.clone();
    }
    chain
}

/// Direct Cedar questions about one resource, the request entities built once
/// per principal.
struct Ask<'a> {
    c: &'a Compiler,
    r: &'a AgentId,
    ents: RefCell<HashMap<AgentId, Option<Rc<Entities>>>>,
}

impl<'a> Ask<'a> {
    fn new(c: &'a Compiler, r: &'a AgentId) -> Self {
        Self {
            c,
            r,
            ents: RefCell::new(HashMap::new()),
        }
    }

    /// The entities of `p` and the resource; `None` when either has no node (a
    /// missing or remote agent: every answer is `false`).
    fn es(&self, p: &AgentId) -> Option<Rc<Entities>> {
        if let Some(e) = self.ents.borrow().get(p) {
            return e.clone();
        }
        let built = (|| {
            let pn = self.c.nodes.get(p)?;
            let es = if p == self.r {
                vec![pn.entity.clone()]
            } else {
                vec![pn.entity.clone(), self.c.nodes.get(self.r)?.entity.clone()]
            };
            Entities::from_entities(es, None)
                .map_err(|e| eprintln!("  [kernel] grant entities do not build: {e}"))
                .ok()
                .map(Rc::new)
        })();
        self.ents.borrow_mut().insert(p.clone(), built.clone());
        built
    }

    /// `p`'s own set on `basis` (no cap) allows `act`.
    fn one(&self, p: &AgentId, act: &Act, basis: Basis) -> bool {
        let Some(ps) = self.c.cedar.set_of(self.c.sets.get(p).map(|s| &**s), basis) else {
            return false;
        };
        let Some(es) = self.es(p) else {
            return false;
        };
        self.c.cedar.decide(ps, &es, p, act, self.r)
    }

    /// `p`'s own set on `basis` (no cap) allows every value of `slot`.
    fn one_all(&self, p: &AgentId, slot: Every, basis: Basis) -> bool {
        let Some(ps) = self.c.cedar.set_of(self.c.sets.get(p).map(|s| &**s), basis) else {
            return false;
        };
        let Some(es) = self.es(p) else {
            return false;
        };
        self.c.cedar.decide_all(ps, &es, p, slot, self.r)
    }

    /// THE CAP: `p` on `basis`, then every ancestor of `p` whose tree does not
    /// hold the resource ([`cap_basis`]).
    fn capped(&self, p: &AgentId, act: &Act, basis: Basis) -> bool {
        if !self.one(p, act, basis) {
            return false;
        }
        let Some(n) = self.c.nodes.get(p) else {
            return false;
        };
        let cap = cap_basis(basis);
        n.cap
            .iter()
            .all(|anc| self.c.in_tree(self.r, anc) || self.one(anc, act, cap))
    }

    /// [`Self::capped`] for every value of `slot`.
    fn capped_all(&self, p: &AgentId, slot: Every, basis: Basis) -> bool {
        if !self.one_all(p, slot, basis) {
            return false;
        }
        let Some(n) = self.c.nodes.get(p) else {
            return false;
        };
        let cap = cap_basis(basis);
        n.cap
            .iter()
            .all(|anc| self.c.in_tree(self.r, anc) || self.one_all(anc, slot, cap))
    }

    /// The highest level `p` holds on the resource, probed with `cands` (the
    /// literals of its and its ancestors' lines), as [`Kernel::held`] answers:
    /// `Own` in its tree, else a create of any candidate bundle and id, else
    /// every field or a candidate field, else every verb or a candidate verb.
    fn held(&self, p: &AgentId, cands: &Candidates, update: &Answers, call: &Answers, all: (bool, bool)) -> Held {
        if !self.c.nodes.contains_key(self.r) {
            return Held::Nothing;
        }
        if self.c.in_tree(self.r, p) {
            return Held::Own;
        }
        let creates = cands
            .bundles
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(PROBE))
            .any(|b| {
                cands.whos.iter().any(|w| {
                    self.capped(
                        p,
                        &Act::Create {
                            bundle: b.to_string(),
                            new_id: sample_id(w),
                        },
                        Basis::Whole,
                    )
                })
            });
        if creates {
            return Held::Create;
        }
        let (call_all, update_all) = all;
        if update_all || cands.fields.iter().any(|f| update.get(f)) {
            return Held::Update;
        }
        if call_all || cands.verbs.iter().any(|v| call.get(v)) {
            return Held::Call;
        }
        Held::Nothing
    }
}

impl Compiler {
    fn new() -> Self {
        Self {
            cedar: Cedar::new(),
            nodes: HashMap::new(),
            kids: HashMap::new(),
            sets: HashMap::new(),
            cands: HashMap::new(),
            reach: HashMap::new(),
            by_target: HashMap::new(),
        }
    }

    /// Is `r` in `anc`'s tree (`anc` itself included)?
    fn in_tree(&self, r: &AgentId, anc: &AgentId) -> bool {
        r == anc || self.nodes.get(r).is_some_and(|n| n.chain.contains(anc))
    }

    /// The node of local agent `a`, from the live tree; `None` for a remote
    /// agent (never an entity).
    fn node_of(&self, k: &Kernel, a: &Agent) -> Option<Arc<Node>> {
        if a.is_remote() {
            return None;
        }
        let chain = grant_chain(k, a);
        let entity = self.cedar.entity(a, &chain)?;
        Some(Arc::new(Node {
            chain: chain.into_boxed_slice(),
            cap: k.ancestor_chain(a).into_boxed_slice(),
            entity,
        }))
    }

    /// Keep `p`'s sets and index its literal targets.
    fn add_sets(&mut self, p: &AgentId, s: Sets) {
        for l in &s.lines {
            if let Target::Id(t) = &l.target {
                self.by_target
                    .entry(AgentId::from(t.as_str()))
                    .or_default()
                    .insert(p.clone());
            }
        }
        self.sets.insert(p.clone(), Arc::new(s));
    }

    /// Drop `p`'s sets, its target index and its candidates.
    fn drop_sets(&mut self, p: &AgentId) {
        self.cands.remove(p);
        let Some(s) = self.sets.remove(p) else {
            return;
        };
        for l in &s.lines {
            if let Target::Id(t) = &l.target {
                let t = AgentId::from(t.as_str());
                if let Some(ps) = self.by_target.get_mut(&t) {
                    ps.remove(p);
                    if ps.is_empty() {
                        self.by_target.remove(&t);
                    }
                }
            }
        }
    }

    /// The draft of slot `x`: the staged one, else a copy of the live one, else
    /// an empty one; `None` when `x` has no node.
    fn touch<'s>(
        &self,
        stage: &'s mut Stage,
        live: &DashMap<AgentId, Arc<Slot>>,
        x: &AgentId,
    ) -> Option<&'s mut Draft> {
        if !stage.contains_key(x) {
            let node = Arc::clone(self.nodes.get(x)?);
            let by = live
                .get(x)
                .filter(|s| Arc::ptr_eq(&s.node, &node))
                .map(|s| s.by.clone())
                .unwrap_or_default();
            stage.insert(x.clone(), Draft { node, by });
        }
        stage.get_mut(x)
    }

    /// The local agents in `t`'s tree (`t` included): every registered agent
    /// below `t` whose chain names it.
    fn subtree(&self, t: &AgentId, out: &mut HashSet<AgentId>) {
        let mut stack = vec![t.clone()];
        let mut seen: HashSet<AgentId> = HashSet::new();
        while let Some(x) = stack.pop() {
            if !seen.insert(x.clone()) {
                continue;
            }
            if self
                .nodes
                .get(&x)
                .is_some_and(|n| &x == t || n.chain.contains(t))
            {
                out.insert(x.clone());
            }
            if let Some(ks) = self.kids.get(&x) {
                stack.extend(ks.iter().cloned());
            }
        }
    }

    /// `p`'s capped answers on `r`, from Cedar; `None` when it holds nothing
    /// there (no entry is the same answer).
    fn entry(&self, p: &AgentId, r: &AgentId, cands: &Candidates) -> Option<Entry> {
        if !self.nodes.contains_key(r) {
            return None;
        }
        let ask = Ask::new(self, r);
        let answers = |names: &mut dyn Iterator<Item = &str>, mk: &dyn Fn(String) -> Act| {
            let other = ask.capped(p, &mk(PROBE.to_string()), Basis::Whole);
            let named: HashMap<Box<str>, bool> = names
                .filter_map(|n| {
                    let a = ask.capped(p, &mk(n.to_string()), Basis::Whole);
                    (a != other).then(|| (Box::from(n), a))
                })
                .collect();
            Answers { named, other }
        };
        let call = answers(&mut cands.verbs.iter().map(String::as_str), &Act::Call);
        let update = answers(
            &mut cands
                .fields
                .iter()
                .map(String::as_str)
                .chain(STRUCTURE.iter().copied()),
            &Act::Update,
        );
        let call_all = ask.capped_all(p, Every::Verb, Basis::Whole);
        let update_all = ask.capped_all(p, Every::Field, Basis::Whole);
        let delete = ask.capped(p, &Act::Delete, Basis::Whole);
        let held = ask.held(p, cands, &update, &call, (call_all, update_all));
        let any = call.any() || update.any() || call_all || update_all || delete || held != Held::Nothing;
        any.then_some(Entry {
            call,
            update,
            call_all,
            update_all,
            delete,
            held,
        })
    }

    /// Compile principal `p` over its reach: its old entries go, its new ones
    /// are staged. A principal without lines keeps no entry.
    fn compile_principal(
        &mut self,
        k: &Kernel,
        p: &AgentId,
        stage: &mut Stage,
        live: &DashMap<AgentId, Arc<Slot>>,
    ) {
        if let Some(old) = self.reach.remove(p) {
            for x in old {
                if let Some(d) = self.touch(stage, live, &x) {
                    d.by.remove(p);
                }
            }
        }
        let (Some(sets), Some(pn)) = (self.sets.get(p).cloned(), self.nodes.get(p).cloned()) else {
            self.cands.remove(p);
            return;
        };
        let mut reach: HashSet<AgentId> = HashSet::new();
        for l in &sets.lines {
            match &l.target {
                Target::Id(t) => self.subtree(&AgentId::from(t.as_str()), &mut reach),
                Target::Parent => {
                    if let Some(par) = pn.chain.first().filter(|par| self.nodes.contains_key(*par)) {
                        reach.insert(par.clone());
                    }
                }
            }
        }
        // the probe literals of its own and its capping ancestors' lines, as
        // the gate collects them
        let mut ids = vec![p.clone()];
        ids.extend(pn.cap.iter().cloned());
        let cands = Arc::new(k.candidates_of(&ids));
        for x in &reach {
            let e = self.entry(p, x, &cands);
            if let Some(d) = self.touch(stage, live, x) {
                match e {
                    Some(e) => {
                        d.by.insert(p.clone(), Arc::new(e));
                    }
                    None => {
                        d.by.remove(p);
                    }
                }
            }
        }
        self.cands.insert(p.clone(), cands);
        self.reach.insert(p.clone(), reach);
    }

    /// Publish the staged slots: each is one swap.
    fn publish(stage: Stage, live: &DashMap<AgentId, Arc<Slot>>) {
        for (x, d) in stage {
            live.insert(x, Arc::new(Slot { node: d.node, by: d.by }));
        }
    }

    /// Rebuild everything from the live tree (cold: a chain moved).
    fn rebuild(&mut self, k: &Kernel, live: &DashMap<AgentId, Arc<Slot>>) {
        self.nodes.clear();
        self.kids.clear();
        self.sets.clear();
        self.cands.clear();
        self.reach.clear();
        self.by_target.clear();
        let agents: Vec<Arc<Agent>> = k.agents.iter().map(|e| Arc::clone(e.value())).collect();
        for a in &agents {
            if let Some(p) = &a.parent_id {
                self.kids.entry(p.clone()).or_default().insert(a.id.clone());
            }
            if let Some(n) = self.node_of(k, a) {
                self.nodes.insert(a.id.clone(), n);
            }
        }
        for a in &agents {
            if self.nodes.contains_key(&a.id) {
                if let Some(s) = self.cedar.sets(&a.id, live_can(a)) {
                    self.add_sets(&a.id, s);
                }
            }
        }
        let mut stage: Stage = self
            .nodes
            .iter()
            .map(|(id, n)| {
                (
                    id.clone(),
                    Draft {
                        node: Arc::clone(n),
                        by: HashMap::new(),
                    },
                )
            })
            .collect();
        let principals: Vec<AgentId> = self.sets.keys().cloned().collect();
        for p in &principals {
            self.compile_principal(k, p, &mut stage, live);
        }
        Self::publish(stage, live);
        live.retain(|id, _| self.nodes.contains_key(id));
    }

    /// The principals holding lines in `id`'s tree, `id` first when it holds any.
    fn principals_under(&self, id: &AgentId) -> Vec<AgentId> {
        let mut out: HashSet<AgentId> = HashSet::new();
        self.subtree(id, &mut out);
        let mut v: Vec<AgentId> = Vec::new();
        if self.sets.contains_key(id) {
            v.push(id.clone());
        }
        v.extend(
            out.into_iter()
                .filter(|x| x != id && self.sets.contains_key(x)),
        );
        v
    }
}

impl Kernel {
    /// Put agent `a` in the tree and compile it. The agent goes into
    /// [`Kernel::agents`] under the writer lock, so a reader that finds it
    /// without a slot waits for the compile ([`Self::slot_of`]).
    pub(crate) fn grants_register(&self, a: &Arc<Agent>) {
        let live = &self.grants.slots;
        let mut c = self.grants.lock();
        let replaced = self.agents.insert(a.id.clone(), Arc::clone(a)).is_some();
        let fresh = !replaced
            && !c.nodes.contains_key(&a.id)
            && c.kids.get(&a.id).is_none_or(HashSet::is_empty);
        if !fresh {
            c.rebuild(self, live);
            return;
        }
        if let Some(p) = &a.parent_id {
            c.kids.entry(p.clone()).or_default().insert(a.id.clone());
        }
        let Some(node) = c.node_of(self, a) else {
            return;
        };
        c.nodes.insert(a.id.clone(), Arc::clone(&node));
        let mut stage: Stage = HashMap::new();
        stage.insert(
            a.id.clone(),
            Draft {
                node: Arc::clone(&node),
                by: HashMap::new(),
            },
        );
        if let Some(s) = c.cedar.sets(&a.id, live_can(a)) {
            c.add_sets(&a.id, s);
        }
        // the principals whose lines reach it: a literal target on its chain or
        // itself (a `$parent` line would be a child's: a fresh id has none)
        let mut reaching: HashSet<AgentId> = HashSet::new();
        for x in std::iter::once(&a.id).chain(node.chain.iter()) {
            if let Some(ps) = c.by_target.get(x) {
                reaching.extend(ps.iter().cloned());
            }
        }
        reaching.remove(&a.id);
        for p in &reaching {
            let Some(cands) = c.cands.get(p).cloned() else {
                continue;
            };
            let e = c.entry(p, &a.id, &cands);
            if let Some(r) = c.reach.get_mut(p) {
                r.insert(a.id.clone());
            }
            if let (Some(e), Some(d)) = (e, stage.get_mut(&a.id)) {
                d.by.insert(p.clone(), Arc::new(e));
            }
        }
        if c.sets.contains_key(&a.id) {
            c.compile_principal(self, &a.id, &mut stage, live);
        }
        Compiler::publish(stage, live);
    }

    /// DROP THE WHOLE TREE (a load replaces it): every agent, and with them the
    /// whole compiled table — the slots and the writer state — under the writer
    /// lock, so no answer outlives the tree it was compiled from and the next
    /// tree compiles from nothing.
    pub(crate) fn grants_clear(&self) {
        let mut c = self.grants.lock();
        self.agents.clear();
        *c = Compiler::new();
        self.grants.slots.clear();
    }

    /// Drop agent `a`, just taken out of the tree: its slot, its entries on
    /// others, and others' entries on it.
    pub(crate) fn grants_unregister(&self, a: &Arc<Agent>) {
        let live = &self.grants.slots;
        let mut c = self.grants.lock();
        if c.kids.get(&a.id).is_some_and(|s| !s.is_empty()) {
            c.rebuild(self, live);
            return;
        }
        c.kids.remove(&a.id);
        if let Some(p) = &a.parent_id {
            if let Some(s) = c.kids.get_mut(p) {
                s.remove(&a.id);
                if s.is_empty() {
                    c.kids.remove(p);
                }
            }
        }
        let Some(node) = c.nodes.remove(&a.id) else {
            live.remove(&a.id);
            return;
        };
        let mut stage: Stage = HashMap::new();
        // as a principal: every entry it holds goes
        if let Some(old) = c.reach.remove(&a.id) {
            for x in old {
                if let Some(d) = c.touch(&mut stage, live, &x) {
                    d.by.remove(&a.id);
                }
            }
        }
        c.drop_sets(&a.id);
        // as a resource: out of every reach
        let mut reaching: HashSet<AgentId> = HashSet::new();
        for x in std::iter::once(&a.id).chain(node.chain.iter()) {
            if let Some(ps) = c.by_target.get(x) {
                reaching.extend(ps.iter().cloned());
            }
        }
        for p in &reaching {
            if let Some(r) = c.reach.get_mut(p) {
                r.remove(&a.id);
            }
        }
        stage.remove(&a.id);
        live.remove(&a.id);
        Compiler::publish(stage, live);
    }

    /// WRITE `id`'s `can` AND RECOMPILE, AS ONE STEP (#1066). `write` runs under
    /// the grants writer lock and answers its result and whether it changed the
    /// `can`; a change recompiles before the lock is let go. So no `can` moves
    /// while a compile reads it (its sets, then its probe literals through
    /// [`Kernel::candidates_of`]), and the view always ends at the last `can`
    /// written. Every write of a live agent's `can` goes through here.
    pub(crate) fn grants_write_can<T>(&self, id: &AgentId, write: impl FnOnce() -> (T, bool)) -> T {
        let mut c = self.grants.lock();
        let (out, changed) = write();
        if changed {
            self.recompile_can(&mut c, id);
        }
        out
    }

    /// Recompile after agent `id`'s `can` was written, under the writer lock:
    /// its sets from the live `can`, then it and every principal below it.
    fn recompile_can(&self, c: &mut Compiler, id: &AgentId) {
        let Some(a) = self.agents.get(id).map(|e| Arc::clone(&e)) else {
            return;
        };
        let live = &self.grants.slots;
        if !c.nodes.contains_key(id) {
            return;
        }
        let can = live_can(&a);
        let same = match c.sets.get(id) {
            Some(s) => s.can == can,
            None => super::solver::lines_of(&can).is_empty(),
        };
        if same {
            return;
        }
        c.drop_sets(id);
        if let Some(s) = c.cedar.sets(id, can) {
            c.add_sets(id, s);
        }
        // `id` itself always: one that lost its lines drops its entries
        let mut affected = c.principals_under(id);
        if !affected.contains(id) {
            affected.insert(0, id.clone());
        }
        let mut stage: Stage = HashMap::new();
        for q in &affected {
            c.compile_principal(self, q, &mut stage, live);
        }
        Compiler::publish(stage, live);
    }

    /// The slot of `id`. A live local agent always has one once its register
    /// returns; one found in the window while its register is compiling (it
    /// entered [`Kernel::agents`] under the writer lock) waits for that lock.
    fn slot_of(&self, id: &AgentId) -> Option<dashmap::mapref::one::Ref<'_, AgentId, Arc<Slot>>> {
        if let Some(s) = self.grants.slots.get(id) {
            return Some(s);
        }
        if !self.local(id) {
            return None;
        }
        drop(self.grants.lock());
        self.grants.slots.get(id)
    }

    /// Is `res` in `anc`'s tree (`anc` itself included)? Read off `res`'s
    /// compiled chain; a missing or remote `res` is in no tree but its own.
    pub(crate) fn in_tree(&self, res: &AgentId, anc: &AgentId) -> bool {
        res == anc || self.slot_of(res).is_some_and(|s| s.node.chain.contains(anc))
    }

    /// Is `id` a live local agent (one position can be read for)?
    fn local(&self, id: &AgentId) -> bool {
        self.agents.get(id).is_some_and(|a| !a.is_remote())
    }

    /// THE HOT GATE, compiled: `caller` on `target` for a call, an update or a
    /// delete on [`Basis::Whole`]; `None` for an act that is not compiled (a
    /// create with a real id). Position (a call on the caller's own tree) is
    /// read off the target's chain; everything else is one entry lookup.
    pub(crate) fn compiled_act(&self, caller: &AgentId, act: &Act, target: &AgentId) -> Option<bool> {
        let Some(slot) = self.slot_of(target) else {
            // no slot: a missing target holds nothing, but a call on oneself is
            // position
            return match act {
                Act::Create { .. } => None,
                Act::Call(_) => Some(target == caller && self.local(caller)),
                _ => Some(false),
            };
        };
        let mine = || {
            (target == caller || slot.node.chain.contains(caller)) && self.local(caller)
        };
        // strictly below the caller: position updates (never a structure field) and deletes
        let below = || target != caller && slot.node.chain.contains(caller) && self.local(caller);
        let e = || slot.by.get(caller);
        Some(match act {
            Act::Call(v) => mine() || e().is_some_and(|e| e.call.get(v)),
            Act::Update(f) => {
                (below() && !STRUCTURE.contains(&f.as_str())) || e().is_some_and(|e| e.update.get(f))
            }
            Act::Delete => below() || e().is_some_and(|e| e.delete),
            Act::Create { .. } => return None,
        })
    }

    /// Every value of `slot` on [`Basis::Whole`], compiled.
    pub(crate) fn compiled_all(&self, caller: &AgentId, slot: Every, target: &AgentId) -> bool {
        let Some(s) = self.slot_of(target) else {
            return false;
        };
        let e = s.by.get(caller);
        match slot {
            Every::Verb => {
                ((target == caller || s.node.chain.contains(caller)) && self.local(caller))
                    || e.is_some_and(|e| e.call_all)
            }
            Every::Field => e.is_some_and(|e| e.update_all),
        }
    }

    /// The highest level `caller` holds on `target`, compiled: `Own` in its
    /// tree, else its entry's, else `Nothing` (a missing or remote target too).
    pub(crate) fn compiled_held(&self, caller: &AgentId, target: &AgentId) -> Held {
        let Some(s) = self.slot_of(target) else {
            return Held::Nothing;
        };
        if target == caller || s.node.chain.contains(caller) {
            return Held::Own;
        }
        s.by.get(caller).map_or(Held::Nothing, |e| e.held)
    }

    /// The principals whose lines name any of `ids` as a literal target (the
    /// index keeps a target whether it is registered or not).
    pub(crate) fn line_holders(&self, ids: &[AgentId]) -> Vec<AgentId> {
        let c = self.grants.lock();
        let mut out: HashSet<AgentId> = HashSet::new();
        for id in ids {
            if let Some(ps) = c.by_target.get(id) {
                out.extend(ps.iter().cloned());
            }
        }
        out.into_iter().collect()
    }

    /// The cold direct check (a create with a real id, the writer's written and
    /// wide bases): Cedar for `caller` on `basis`, then the cap. Nothing is kept.
    pub(crate) fn capped_direct(&self, caller: &AgentId, act: &Act, target: &AgentId, basis: Basis) -> bool {
        let c = self.grants.lock();
        Ask::new(&c, target).capped(caller, act, basis)
    }

    /// [`Self::capped_direct`] for every value of `slot`.
    pub(crate) fn capped_all_direct(&self, caller: &AgentId, slot: Every, target: &AgentId, basis: Basis) -> bool {
        let c = self.grants.lock();
        Ask::new(&c, target).capped_all(caller, slot, basis)
    }
}

#[cfg(test)]
impl Kernel {
    /// `principal`'s own set on `basis` (no cap) allows `act` on `resource`.
    pub(crate) fn cedar_on(&self, principal: &AgentId, act: &Act, resource: &AgentId, basis: Basis) -> bool {
        let c = self.grants.lock();
        Ask::new(&c, resource).one(principal, act, basis)
    }

    /// [`Self::cedar_on`] on the whole set.
    pub(crate) fn cedar(&self, principal: &AgentId, act: &Act, resource: &AgentId) -> bool {
        self.cedar_on(principal, act, resource, Basis::Whole)
    }

    /// [`Self::cedar_on`] on the written set.
    pub(crate) fn cedar_written(&self, principal: &AgentId, act: &Act, resource: &AgentId) -> bool {
        self.cedar_on(principal, act, resource, Basis::Written)
    }

    /// `principal`'s own set on `basis` (no cap) allows every value of `slot`.
    pub(crate) fn cedar_all(&self, principal: &AgentId, slot: Every, resource: &AgentId, basis: Basis) -> bool {
        let c = self.grants.lock();
        Ask::new(&c, resource).one_all(principal, slot, basis)
    }

    /// A given set's decision over the request's two compiled entities.
    pub(crate) fn decide_with(
        &self,
        ps: &cedar_policy::PolicySet,
        principal: &AgentId,
        act: &Act,
        resource: &AgentId,
    ) -> bool {
        let c = self.grants.lock();
        let Some(es) = Ask::new(&c, resource).es(principal) else {
            return false;
        };
        c.cedar.decide(ps, &es, principal, act, resource)
    }

    /// The compiled entity of `id`.
    pub(crate) fn grant_entity(&self, id: &AgentId) -> Option<Entity> {
        self.grants.lock().nodes.get(id).map(|n| n.entity.clone())
    }

    /// The principals' sets as compiled.
    pub(crate) fn grant_sets(&self) -> HashMap<AgentId, Arc<Sets>> {
        self.grants.lock().sets.clone()
    }

    /// [`Self::held`] probed directly with `cands` (no table).
    pub(crate) fn held_from(&self, caller: &AgentId, target: &AgentId, cands: &Candidates) -> Held {
        let c = self.grants.lock();
        let ask = Ask::new(&c, target);
        let answers = |names: &std::collections::BTreeSet<String>, mk: &dyn Fn(String) -> Act| Answers {
            named: names
                .iter()
                .map(|n| (Box::from(n.as_str()), ask.capped(caller, &mk(n.clone()), Basis::Whole)))
                .collect(),
            other: false,
        };
        let call = answers(&cands.verbs, &Act::Call);
        let update = answers(&cands.fields, &Act::Update);
        let all = (
            ask.capped_all(caller, Every::Verb, Basis::Whole),
            ask.capped_all(caller, Every::Field, Basis::Whole),
        );
        ask.held(caller, cands, &update, &call, all)
    }

    /// Every slot's entries, as `(principal, resource) -> entry`.
    pub(crate) fn grant_entries(&self) -> HashMap<(AgentId, AgentId), Entry> {
        let mut out = HashMap::new();
        for s in self.grants.slots.iter() {
            for (p, e) in &s.by {
                out.insert((p.clone(), s.key().clone()), (**e).clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
