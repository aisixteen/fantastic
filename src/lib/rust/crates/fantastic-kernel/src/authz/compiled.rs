//! COMPILED GRANTS (#851, #860): Cedar stays the source of truth, and its
//! answers are compiled into one immutable SNAPSHOT on every tree or `can`
//! change, so a call never runs Cedar.
//!
//! - **The snapshot.** One [`Snapshot`], swapped whole (one `ArcSwap` store)
//!   at the end of every change: every slot a change rebuilds appears at once,
//!   and a reader that loaded a snapshot keeps reading that one version. Its
//!   slots sit in chunks shared between snapshots, so a change copies only the
//!   chunks it touches.
//! - **Interned ids.** Every local agent with a [`Node`] holds an [`Ix`]: its
//!   slot index and that index's generation. A freed index is reused with the
//!   next generation, so a handle read before an unregister never finds the
//!   agent that reused its index. Entries are keyed by the principal's `Ix`.
//! - **The slot.** One [`Slot`] per local agent (a resource): its [`Node`] and,
//!   per principal whose lines reach it, that principal's CAPPED answers
//!   ([`Entry`]: the principal's lines and every ancestor whose tree does not
//!   hold the resource).
//! - **O(1) ancestor check.** A node keeps its interned ancestors as a set
//!   ([`Node::up`]) and the chain's tail that has no node (a remote agent or a
//!   missing parent: the walk ends there, so it is at most one id) beside it
//!   ([`Node::rest`]). "Is `r` in `anc`'s tree" is one set lookup.
//! - **Verb and field bitsets.** Verb and field names are interned per
//!   snapshot ([`Names`]); an [`Answers`] is the bitset of the named values
//!   whose answer differs from [`PROBE`]'s, plus that answer.
//! - **The exactness rule.** The generated policies test `context.verb` and
//!   `context.field` only with `[literal,…].contains(..)`, and the forbids name
//!   only [`STRUCTURE`]. So for a verb or field no line on the principal's chain
//!   names, every decision equals the decision for [`PROBE`]. The differential
//!   unit (`compiled/tests.rs`) pins it against direct Cedar.
//! - **What is not compiled: Cedar per call, off the writer lock.** A create
//!   with a real new id (an arbitrary id against `like` patterns cannot be
//!   enumerated) and the writer checks' written and wide bases ask Cedar per
//!   call. Everything Cedar reads is built once and published IN the snapshot,
//!   by the same swap: each slot's [`Node`] holds its Cedar entity and the
//!   principal's [`Sets`] (its policy sets, built once per `can`), and the
//!   evaluator is one shared [`Cedar`]. A call loads the snapshot and asks
//!   Cedar with no lock ([`Published`]); nothing it decides is kept.
//!   Which `create` lines cover a new id under a node (the forced fields of
//!   a create, a forced field at an update) is Cedar's on the same path: the
//!   lines' `who` set in [`Sets`] ([`Kernel::who_lines`]).
//! - **Tree reach in the Cedar path is Cedar's `in`.** The cap's "does this
//!   ancestor's tree hold the resource" and the `Own` level of a probe ask
//!   Cedar `resource in principal` over the resource's entity ([`Ask::in_tree`]).
//!   The O(1) [`Node::up`] lookup stays the snapshot fast path (the gate's
//!   position, [`Kernel::in_tree`]).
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
//!   that leaves children behind) rebuilds the whole snapshot: cold.

use super::line::{Level, Line, Target, What};
use super::solver::{lines_of, Act, Basis, Cedar, Sets, Slot as Every, STRUCTURE};
use crate::agent::{Agent, AgentId};
use crate::kernel::Kernel;
use crate::send::gate::{sample_id, Candidates, Held, PROBE};
use arc_swap::ArcSwap;
use cedar_policy::{Entities, Entity};
use dashmap::DashMap;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// An interned agent: its slot index (the low half) and that index's
/// generation (the high half).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Ix(u64);

impl Ix {
    fn new(index: u32, gen: u32) -> Self {
        Self((u64::from(gen) << 32) | u64::from(index))
    }

    fn index(self) -> usize {
        (self.0 & u64::from(u32::MAX)) as usize
    }
}

/// The hasher of [`Ix`] keys: one multiply, no string.
#[derive(Default)]
pub(crate) struct IxHasher(u64);

impl Hasher for IxHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0 ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

type IxBuild = BuildHasherDefault<IxHasher>;
/// A set of interned agents.
pub(crate) type IxSet = HashSet<Ix, IxBuild>;
/// A map keyed by interned agents.
pub(crate) type IxMap<V> = HashMap<Ix, V, IxBuild>;

/// A fixed bitset over interned names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bits(Box<[u64]>);

impl Bits {
    fn of(on: impl IntoIterator<Item = u32>) -> Self {
        let on: Vec<u32> = on.into_iter().collect();
        let Some(top) = on.iter().max() else {
            return Self::default();
        };
        let mut w = vec![0u64; *top as usize / 64 + 1];
        for i in on {
            w[i as usize / 64] |= 1u64 << (i % 64);
        }
        Self(w.into_boxed_slice())
    }

    fn has(&self, i: u32) -> bool {
        self.0
            .get(i as usize / 64)
            .is_some_and(|w| (*w >> (i % 64)) & 1 == 1)
    }
}

/// The verb and field names a snapshot's answers index: append-only until a
/// rebuild starts a new table.
#[derive(Debug, Clone, Default)]
pub(crate) struct Names(HashMap<Box<str>, u32>);

/// The answers for one slot's values: the named values whose answer differs
/// from the answer for any value no line names ([`PROBE`]'s), as a bitset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Answers {
    flip: Bits,
    other: bool,
}

impl Answers {
    /// The answer for `v`, its name read in `names`.
    pub(crate) fn get(&self, names: &Names, v: &str) -> bool {
        names
            .0
            .get(v)
            .map_or(self.other, |i| self.other ^ self.flip.has(*i))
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

/// One local agent's place in the tree, as Cedar sees it.
pub(crate) struct Node {
    /// Its interned id.
    pub(crate) ix: Ix,
    /// Its ancestors, root-ward (the parent first). A chain ends at the root, at
    /// a remote agent, or at a missing parent (its id still an ancestor).
    chain: Box<[AgentId]>,
    /// The ancestors of [`Self::chain`] that hold a node, interned.
    pub(crate) up: IxSet,
    /// The ancestors that hold no node: the chain's tail when it ends at a
    /// remote agent or a missing parent.
    rest: Box<[AgentId]>,
    /// The agents that CAP it, root-ward: the gate's ancestor walk
    /// ([`Kernel::ancestor_chain`]), which goes on through a remote ancestor to
    /// its parents where [`Self::chain`] (Cedar's closure) ends.
    cap: Box<[AgentId]>,
    /// The Cedar entity: `Agent in [every ancestor] {id, bundle, parent?}`.
    entity: Entity,
}

impl Node {
    /// Is `anc` (interned as `ix`, when it holds a node) an ancestor? One set
    /// lookup, at any depth.
    pub(crate) fn above(&self, anc: &AgentId, ix: Option<Ix>) -> bool {
        ix.is_some_and(|i| self.up.contains(&i)) || self.rest.contains(anc)
    }
}

/// One resource's compiled grants: replaced whole on every change that
/// touches it.
pub(crate) struct Slot {
    /// Its place in the tree.
    pub(crate) node: Arc<Node>,
    /// Per principal whose lines reach it and hold anything: the capped answers.
    pub(crate) by: IxMap<Arc<Entry>>,
    /// Its own policy sets as a principal (none without lines): what Cedar
    /// reads per call, built once per `can`.
    pub(crate) sets: Option<Arc<Sets>>,
}

/// Slots per chunk.
const CHUNK: usize = 64;

/// A chunk of slots, shared between snapshots until a change touches it.
type Chunk = Arc<[Option<Arc<Slot>>]>;

/// THE SNAPSHOT: every slot and the names its answers index, as of one change.
pub(crate) struct Snapshot {
    chunks: Vec<Chunk>,
    pub(crate) names: Arc<Names>,
}

impl Snapshot {
    fn empty() -> Self {
        Self {
            chunks: Vec::new(),
            names: Arc::new(Names::default()),
        }
    }

    /// The slot of `ix`; `None` when its index holds none or another
    /// generation's.
    pub(crate) fn slot(&self, ix: Ix) -> Option<&Slot> {
        let i = ix.index();
        self.chunks
            .get(i / CHUNK)?
            .get(i % CHUNK)?
            .as_deref()
            .filter(|s| s.node.ix == ix)
    }

    #[cfg(test)]
    fn slots(&self) -> impl Iterator<Item = &Slot> {
        self.chunks
            .iter()
            .flat_map(|c| c.iter().flatten().map(|s| &**s))
    }
}

/// What readers share: the id table and the snapshot.
struct Tables {
    /// Per interned agent: its handle. Written only under the writer lock.
    ids: DashMap<AgentId, Ix>,
    /// THE SNAPSHOT: read by every call, stored only under the writer lock.
    snap: ArcSwap<Snapshot>,
    /// The Cedar evaluator (immutable, shared with the writer).
    cedar: Arc<Cedar>,
}

impl Tables {
    fn ix(&self, id: &AgentId) -> Option<Ix> {
        self.ids.get(id).map(|e| *e)
    }
}

/// The compiled grants the kernel keeps beside its agents.
pub(crate) struct Compiled {
    t: Tables,
    /// The writer state: the Cedar sets, the reach index. One lock for every
    /// compile and every cold direct check.
    w: Mutex<Compiler>,
}

impl Compiled {
    pub(crate) fn new() -> Self {
        let cedar = Arc::new(Cedar::new());
        Self {
            t: Tables {
                ids: DashMap::new(),
                snap: ArcSwap::from_pointee(Snapshot::empty()),
                cedar: Arc::clone(&cedar),
            },
            w: Mutex::new(Compiler::new(Alloc::default(), cedar)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Compiler> {
        self.w.lock().expect("grants writer poisoned")
    }
}

/// A reader's view of one slot: the snapshot it was found in.
struct View {
    snap: arc_swap::Guard<Arc<Snapshot>>,
    ix: Ix,
}

impl View {
    fn slot(&self) -> &Slot {
        self.snap.slot(self.ix).expect("a view holds its slot")
    }
}

/// A slot being rebuilt before it is published.
struct Draft {
    node: Arc<Node>,
    by: IxMap<Arc<Entry>>,
}

/// The slots one change rebuilds, published together at its end.
type Stage = HashMap<AgentId, Draft>;

/// The index allocator: kept across a tree reload, so no handle of the old
/// tree matches one of the new.
#[derive(Default)]
struct Alloc {
    /// Per index: its current generation.
    gens: Vec<u32>,
    /// The freed indices.
    free: Vec<u32>,
}

/// One principal's capped answers on one resource, before its names are
/// interned.
struct Raw {
    call: (HashMap<Box<str>, bool>, bool),
    update: (HashMap<Box<str>, bool>, bool),
    call_all: bool,
    update_all: bool,
    delete: bool,
    held: Held,
}

/// The writer state.
struct Compiler {
    cedar: Arc<Cedar>,
    alloc: Alloc,
    /// The names of the next snapshot (the published one's, shared until a
    /// new name is added).
    names: Arc<Names>,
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
    let mut seen: HashSet<AgentId> = HashSet::new();
    let mut next = a.parent_id.clone();
    while let Some(pid) = next {
        if pid == a.id || !seen.insert(pid.clone()) {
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

/// Where an [`Ask`] reads nodes, sets and the evaluator: the writer's state
/// while it compiles, or a published snapshot ([`Published`], no lock).
trait Src {
    fn cedar(&self) -> &Cedar;
    fn node(&self, id: &AgentId) -> Option<&Arc<Node>>;
    fn sets(&self, id: &AgentId) -> Option<&Arc<Sets>>;
}

impl Src for Compiler {
    fn cedar(&self) -> &Cedar {
        &self.cedar
    }

    fn node(&self, id: &AgentId) -> Option<&Arc<Node>> {
        self.nodes.get(id)
    }

    fn sets(&self, id: &AgentId) -> Option<&Arc<Sets>> {
        self.sets.get(id)
    }
}

/// One published snapshot as Cedar's source: every node and set as of one
/// change, read with no lock.
struct Published<'a> {
    t: &'a Tables,
    snap: &'a Snapshot,
}

impl Published<'_> {
    fn slot(&self, id: &AgentId) -> Option<&Slot> {
        self.snap.slot(self.t.ix(id)?)
    }
}

impl Src for Published<'_> {
    fn cedar(&self) -> &Cedar {
        &self.t.cedar
    }

    fn node(&self, id: &AgentId) -> Option<&Arc<Node>> {
        self.slot(id).map(|s| &s.node)
    }

    fn sets(&self, id: &AgentId) -> Option<&Arc<Sets>> {
        self.slot(id)?.sets.as_ref()
    }
}

/// Direct Cedar questions about one resource, the request entities built once
/// per principal.
struct Ask<'a> {
    c: &'a dyn Src,
    r: &'a AgentId,
    ents: RefCell<HashMap<AgentId, Option<Rc<Entities>>>>,
    /// Per ancestor asked: does its tree hold the resource (Cedar's `in`)?
    tree: RefCell<HashMap<AgentId, bool>>,
}

impl<'a> Ask<'a> {
    fn new(c: &'a dyn Src, r: &'a AgentId) -> Self {
        Self {
            c,
            r,
            ents: RefCell::new(HashMap::new()),
            tree: RefCell::new(HashMap::new()),
        }
    }

    /// The entities of `p` and the resource; `None` when either has no node (a
    /// missing or remote agent: every answer is `false`).
    fn es(&self, p: &AgentId) -> Option<Rc<Entities>> {
        if let Some(e) = self.ents.borrow().get(p) {
            return e.clone();
        }
        let built = (|| {
            let pn = self.c.node(p)?;
            let es = if p == self.r {
                vec![pn.entity.clone()]
            } else {
                vec![pn.entity.clone(), self.c.node(self.r)?.entity.clone()]
            };
            Entities::from_entities(es, None)
                .map_err(|e| crate::elog!("  [kernel] grant entities do not build: {e}"))
                .ok()
                .map(Rc::new)
        })();
        self.ents.borrow_mut().insert(p.clone(), built.clone());
        built
    }

    /// Is the resource in `anc`'s tree (`anc` itself included)? Cedar's
    /// `resource in principal` over the resource's entity; a resource with no
    /// node is in no tree but its own.
    fn in_tree(&self, anc: &AgentId) -> bool {
        if self.r == anc {
            return true;
        }
        if let Some(b) = self.tree.borrow().get(anc) {
            return *b;
        }
        let b = self
            .es(self.r)
            .is_some_and(|es| self.c.cedar().within(&es, self.r, anc));
        self.tree.borrow_mut().insert(anc.clone(), b);
        b
    }

    /// `p`'s own set on `basis` (no cap) allows `act`.
    fn one(&self, p: &AgentId, act: &Act, basis: Basis) -> bool {
        let cedar = self.c.cedar();
        let Some(ps) = cedar.set_of(self.c.sets(p).map(|s| &**s), basis) else {
            return false;
        };
        let Some(es) = self.es(p) else {
            return false;
        };
        cedar.decide(ps, &es, p, act, self.r)
    }

    /// `p`'s own set on `basis` (no cap) allows every value of `slot`.
    fn one_all(&self, p: &AgentId, slot: Every, basis: Basis) -> bool {
        let cedar = self.c.cedar();
        let Some(ps) = cedar.set_of(self.c.sets(p).map(|s| &**s), basis) else {
            return false;
        };
        let Some(es) = self.es(p) else {
            return false;
        };
        cedar.decide_all(ps, &es, p, slot, self.r)
    }

    /// THE CAP: `p` on `basis`, then every ancestor of `p` whose tree does not
    /// hold the resource ([`cap_basis`]).
    fn capped(&self, p: &AgentId, act: &Act, basis: Basis) -> bool {
        if !self.one(p, act, basis) {
            return false;
        }
        let Some(n) = self.c.node(p) else {
            return false;
        };
        let cap = cap_basis(basis);
        n.cap
            .iter()
            .all(|anc| self.in_tree(anc) || self.one(anc, act, cap))
    }

    /// [`Self::capped`] for every value of `slot`.
    fn capped_all(&self, p: &AgentId, slot: Every, basis: Basis) -> bool {
        if !self.one_all(p, slot, basis) {
            return false;
        }
        let Some(n) = self.c.node(p) else {
            return false;
        };
        let cap = cap_basis(basis);
        n.cap
            .iter()
            .all(|anc| self.in_tree(anc) || self.one_all(anc, slot, cap))
    }

    /// The highest level `p` holds on the resource, probed with `cands` (the
    /// literals of its and its ancestors' lines), as [`Kernel::held`] answers:
    /// `Own` in its tree, else a create of any candidate bundle and id, else
    /// every field or a candidate field, else every verb or a candidate verb.
    fn held(
        &self,
        p: &AgentId,
        cands: &Candidates,
        update: &dyn Fn(&str) -> bool,
        call: &dyn Fn(&str) -> bool,
        all: (bool, bool),
    ) -> Held {
        if self.c.node(self.r).is_none() {
            return Held::Nothing;
        }
        if self.in_tree(p) {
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
        if update_all || cands.fields.iter().any(|f| update(f)) {
            return Held::Update;
        }
        if call_all || cands.verbs.iter().any(|v| call(v)) {
            return Held::Call;
        }
        Held::Nothing
    }
}

impl Compiler {
    fn new(alloc: Alloc, cedar: Arc<Cedar>) -> Self {
        Self {
            cedar,
            alloc,
            names: Arc::new(Names::default()),
            nodes: HashMap::new(),
            kids: HashMap::new(),
            sets: HashMap::new(),
            cands: HashMap::new(),
            reach: HashMap::new(),
            by_target: HashMap::new(),
        }
    }

    /// The handle of `id`, interned now if it has none.
    fn intern(&mut self, t: &Tables, id: &AgentId) -> Ix {
        if let Some(ix) = t.ix(id) {
            return ix;
        }
        let a = &mut self.alloc;
        let index = a.free.pop().unwrap_or_else(|| {
            a.gens.push(0);
            u32::try_from(a.gens.len() - 1).expect("fewer than 2^32 agents")
        });
        let ix = Ix::new(index, a.gens[index as usize]);
        t.ids.insert(id.clone(), ix);
        ix
    }

    /// Free `id`'s handle (after the snapshot without its slot is published):
    /// its index comes back with the next generation.
    fn release(&mut self, t: &Tables, id: &AgentId) {
        if let Some((_, ix)) = t.ids.remove(id) {
            let i = ix.index();
            self.alloc.gens[i] = self.alloc.gens[i].wrapping_add(1);
            self.alloc.free.push(i as u32);
        }
    }

    /// The index of `name` in the next snapshot's names, added if new.
    fn name(&mut self, name: &str) -> u32 {
        if let Some(i) = self.names.0.get(name) {
            return *i;
        }
        let names = Arc::make_mut(&mut self.names);
        let i = u32::try_from(names.0.len()).expect("fewer than 2^32 names");
        names.0.insert(Box::from(name), i);
        i
    }

    /// The handle of `id` when it holds a node.
    fn ix_of(&self, id: &AgentId) -> Option<Ix> {
        self.nodes.get(id).map(|n| n.ix)
    }

    /// The chain and entity of local agent `a`, from the live tree; `None` for
    /// a remote agent (never an entity).
    fn chain_of(&self, k: &Kernel, a: &Agent) -> Option<(Vec<AgentId>, Entity)> {
        if a.is_remote() {
            return None;
        }
        let chain = grant_chain(k, a);
        let entity = self.cedar.entity(a, &chain)?;
        Some((chain, entity))
    }

    /// The node of `a` (already interned as `ix`): its ancestors split into the
    /// ones holding a node (`ix_of` answers their handle) and the rest.
    fn node(
        ix_of: &dyn Fn(&AgentId) -> Option<Ix>,
        k: &Kernel,
        a: &Agent,
        ix: Ix,
        chain: Vec<AgentId>,
        entity: Entity,
    ) -> Arc<Node> {
        let mut up = IxSet::default();
        let mut rest: Vec<AgentId> = Vec::new();
        for id in &chain {
            match ix_of(id) {
                Some(i) => {
                    up.insert(i);
                }
                None => rest.push(id.clone()),
            }
        }
        Arc::new(Node {
            ix,
            chain: chain.into_boxed_slice(),
            up,
            rest: rest.into_boxed_slice(),
            cap: k.ancestor_chain(a).into_boxed_slice(),
            entity,
        })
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
    fn touch<'s>(&self, stage: &'s mut Stage, t: &Tables, x: &AgentId) -> Option<&'s mut Draft> {
        if !stage.contains_key(x) {
            let node = Arc::clone(self.nodes.get(x)?);
            let by = t
                .snap
                .load()
                .slot(node.ix)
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
        let tix = self.ix_of(t);
        let mut stack = vec![t.clone()];
        let mut seen: HashSet<AgentId> = HashSet::new();
        while let Some(x) = stack.pop() {
            if !seen.insert(x.clone()) {
                continue;
            }
            if self
                .nodes
                .get(&x)
                .is_some_and(|n| &x == t || n.above(t, tix))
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
    fn entry(&self, p: &AgentId, r: &AgentId, cands: &Candidates) -> Option<Raw> {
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
            (named, other)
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
        let get = |a: &(HashMap<Box<str>, bool>, bool), v: &str| a.0.get(v).copied().unwrap_or(a.1);
        let held = ask.held(
            p,
            cands,
            &|f: &str| get(&update, f),
            &|v: &str| get(&call, v),
            (call_all, update_all),
        );
        let any = |a: &(HashMap<Box<str>, bool>, bool)| a.1 || !a.0.is_empty();
        let held_any =
            any(&call) || any(&update) || call_all || update_all || delete || held != Held::Nothing;
        held_any.then_some(Raw {
            call,
            update,
            call_all,
            update_all,
            delete,
            held,
        })
    }

    /// `raw` with its names interned: the entry a slot keeps.
    fn seal(&mut self, raw: Raw) -> Entry {
        let mut bits = |(named, other): (HashMap<Box<str>, bool>, bool)| Answers {
            flip: Bits::of(named.keys().map(|n| self.name(n)).collect::<Vec<u32>>()),
            other,
        };
        let call = bits(raw.call);
        let update = bits(raw.update);
        Entry {
            call,
            update,
            call_all: raw.call_all,
            update_all: raw.update_all,
            delete: raw.delete,
            held: raw.held,
        }
    }

    /// Compile principal `p` over its reach: its old entries go, its new ones
    /// are staged. A principal without lines keeps no entry.
    fn compile_principal(&mut self, k: &Kernel, p: &AgentId, stage: &mut Stage, t: &Tables) {
        let pix = self.ix_of(p);
        if let Some(old) = self.reach.remove(p) {
            for x in old {
                if let (Some(d), Some(pix)) = (self.touch(stage, t, &x), pix) {
                    d.by.remove(&pix);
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
                Target::Id(tg) => self.subtree(&AgentId::from(tg.as_str()), &mut reach),
                Target::Parent => {
                    if let Some(par) = pn.chain.first().filter(|par| self.nodes.contains_key(*par))
                    {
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
            let e = self.entry(p, x, &cands).map(|raw| Arc::new(self.seal(raw)));
            if let Some(d) = self.touch(stage, t, x) {
                match e {
                    Some(e) => {
                        d.by.insert(pn.ix, e);
                    }
                    None => {
                        d.by.remove(&pn.ix);
                    }
                }
            }
        }
        self.cands.insert(p.clone(), cands);
        self.reach.insert(p.clone(), reach);
    }

    /// Publish the staged slots and drop the `gone` ones, as ONE snapshot
    /// store; `whole` starts from no slot (a rebuild), else from the live
    /// snapshot, copying only the chunks the change touches.
    fn publish(&self, t: &Tables, stage: Stage, gone: &[Ix], whole: bool) {
        let mut chunks: Vec<Chunk> = if whole {
            Vec::new()
        } else {
            t.snap.load().chunks.clone()
        };
        let mut touched: HashMap<usize, Vec<Option<Arc<Slot>>>> = HashMap::new();
        let mut put = |i: usize, v: Option<Arc<Slot>>, only: Option<Ix>| {
            let c = i / CHUNK;
            let ch = touched.entry(c).or_insert_with(|| {
                chunks
                    .get(c)
                    .map_or_else(|| vec![None; CHUNK], |a| a.to_vec())
            });
            if only.is_none_or(|ix| ch[i % CHUNK].as_ref().is_some_and(|s| s.node.ix == ix)) {
                ch[i % CHUNK] = v;
            }
        };
        for ix in gone {
            put(ix.index(), None, Some(*ix));
        }
        for (id, d) in stage {
            let ix = d.node.ix;
            let sets = self.sets.get(&id).cloned();
            put(
                ix.index(),
                Some(Arc::new(Slot {
                    node: d.node,
                    by: d.by,
                    sets,
                })),
                None,
            );
        }
        for (c, v) in touched {
            while chunks.len() <= c {
                chunks.push(Arc::from(vec![None; CHUNK]));
            }
            chunks[c] = Arc::from(v);
        }
        while chunks.last().is_some_and(|c| c.iter().all(Option::is_none)) {
            chunks.pop();
        }
        t.snap.store(Arc::new(Snapshot {
            chunks,
            names: Arc::clone(&self.names),
        }));
    }

    /// Rebuild everything from the live tree (cold: a chain moved): a new
    /// snapshot with a new names table. A surviving agent keeps its handle;
    /// the handles of agents gone from the tree are freed once it is published.
    fn rebuild(&mut self, k: &Kernel, t: &Tables) {
        self.nodes.clear();
        self.kids.clear();
        self.sets.clear();
        self.cands.clear();
        self.reach.clear();
        self.by_target.clear();
        self.names = Arc::new(Names::default());
        let agents: Vec<Arc<Agent>> = k.agents.iter().map(|e| Arc::clone(e.value())).collect();
        let mut built: Vec<(&Arc<Agent>, Ix, Vec<AgentId>, Entity)> = Vec::new();
        for a in &agents {
            if let Some(p) = &a.parent_id {
                self.kids.entry(p.clone()).or_default().insert(a.id.clone());
            }
            if let Some((chain, entity)) = self.chain_of(k, a) {
                // every node interned before any node reads its ancestors
                let ix = self.intern(t, &a.id);
                built.push((a, ix, chain, entity));
            }
        }
        // the new nodes' handles: a handle of an agent gone from the tree is
        // still in `t.ids` (readers of the live snapshot use it) but is no
        // node's ancestor
        let fresh: HashMap<AgentId, Ix> = built
            .iter()
            .map(|(a, ix, ..)| (a.id.clone(), *ix))
            .collect();
        let stale: Vec<AgentId> = t
            .ids
            .iter()
            .filter(|e| !fresh.contains_key(e.key()))
            .map(|e| e.key().clone())
            .collect();
        let ix_of = |id: &AgentId| fresh.get(id).copied();
        for (a, ix, chain, entity) in built {
            let n = Self::node(&ix_of, k, a, ix, chain, entity);
            self.nodes.insert(a.id.clone(), n);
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
                        by: IxMap::default(),
                    },
                )
            })
            .collect();
        let principals: Vec<AgentId> = self.sets.keys().cloned().collect();
        for p in &principals {
            self.compile_principal(k, p, &mut stage, t);
        }
        self.publish(t, stage, &[], true);
        for id in &stale {
            self.release(t, id);
        }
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

/// Does the create line `l` force a `can` naming any of `ids`, at any depth?
fn forces_line_on(l: &Line, ids: &[AgentId]) -> bool {
    let Level::Create {
        what: What::Bundles(m),
        ..
    } = &l.level
    else {
        return false;
    };
    m.values()
        .filter_map(|fields| fields.get("can"))
        .any(|can| {
            lines_of(can).iter().any(|f| {
                matches!(&f.target, Target::Id(t) if ids.iter().any(|i| i.as_str() == t))
                    || forces_line_on(f, ids)
            })
        })
}

impl Kernel {
    /// Put agent `a` in the tree and compile it. The agent goes into
    /// [`Kernel::agents`] under the writer lock, so a reader that finds it
    /// without a slot waits for the compile ([`Self::view`]).
    pub(crate) fn grants_register(&self, a: &Arc<Agent>) {
        let t = &self.grants.t;
        let mut c = self.grants.lock();
        let replaced = self.agents.insert(a.id.clone(), Arc::clone(a)).is_some();
        let fresh = !replaced
            && !c.nodes.contains_key(&a.id)
            && c.kids.get(&a.id).is_none_or(HashSet::is_empty);
        if !fresh {
            c.rebuild(self, t);
            return;
        }
        if let Some(p) = &a.parent_id {
            c.kids.entry(p.clone()).or_default().insert(a.id.clone());
        }
        let Some((chain, entity)) = c.chain_of(self, a) else {
            return;
        };
        let ix = c.intern(t, &a.id);
        let node = Compiler::node(&|id| c.ix_of(id), self, a, ix, chain, entity);
        c.nodes.insert(a.id.clone(), Arc::clone(&node));
        let mut stage: Stage = HashMap::new();
        stage.insert(
            a.id.clone(),
            Draft {
                node: Arc::clone(&node),
                by: IxMap::default(),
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
            let (Some(cands), Some(pix)) = (c.cands.get(p).cloned(), c.ix_of(p)) else {
                continue;
            };
            let e = c.entry(p, &a.id, &cands).map(|raw| Arc::new(c.seal(raw)));
            if let Some(r) = c.reach.get_mut(p) {
                r.insert(a.id.clone());
            }
            if let (Some(e), Some(d)) = (e, stage.get_mut(&a.id)) {
                d.by.insert(pix, e);
            }
        }
        if c.sets.contains_key(&a.id) {
            c.compile_principal(self, &a.id, &mut stage, t);
        }
        c.publish(t, stage, &[], false);
    }

    /// DROP THE WHOLE TREE (a load replaces it): every agent, and with them the
    /// whole compiled snapshot and the writer state, under the writer lock, so
    /// no answer outlives the tree it was compiled from and the next tree
    /// compiles from nothing. The index allocator stays: no handle of the old
    /// tree matches one of the new.
    pub(crate) fn grants_clear(&self) {
        let t = &self.grants.t;
        let mut c = self.grants.lock();
        self.agents.clear();
        let alloc = std::mem::take(&mut c.alloc);
        *c = Compiler::new(alloc, Arc::clone(&t.cedar));
        t.snap.store(Arc::new(Snapshot::empty()));
        let ids: Vec<AgentId> = t.ids.iter().map(|e| e.key().clone()).collect();
        for id in &ids {
            c.release(t, id);
        }
    }

    /// Drop agent `a`, just taken out of the tree: its slot, its entries on
    /// others, and others' entries on it.
    pub(crate) fn grants_unregister(&self, a: &Arc<Agent>) {
        let t = &self.grants.t;
        let mut c = self.grants.lock();
        if c.kids.get(&a.id).is_some_and(|s| !s.is_empty()) {
            c.rebuild(self, t);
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
            return;
        };
        let mut stage: Stage = HashMap::new();
        // as a principal: every entry it holds goes
        if let Some(old) = c.reach.remove(&a.id) {
            for x in old {
                if let Some(d) = c.touch(&mut stage, t, &x) {
                    d.by.remove(&node.ix);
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
        c.publish(t, stage, &[node.ix], false);
        c.release(t, &a.id);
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
        let t = &self.grants.t;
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
        // its own slot carries its new sets
        c.touch(&mut stage, t, id);
        for q in &affected {
            c.compile_principal(self, q, &mut stage, t);
        }
        c.publish(t, stage, &[], false);
    }

    /// The view of `id`'s slot. A live local agent always has one once its
    /// register returns; one found in the window while its register is
    /// compiling (it entered [`Kernel::agents`] under the writer lock) waits
    /// for that lock.
    fn view(&self, id: &AgentId) -> Option<View> {
        let t = &self.grants.t;
        let find = || {
            let ix = t.ix(id)?;
            let snap = t.snap.load();
            snap.slot(ix).is_some().then_some(View { snap, ix })
        };
        if let Some(v) = find() {
            return Some(v);
        }
        if !self.local(id) {
            return None;
        }
        drop(self.grants.lock());
        find()
    }

    /// Is `res` in `anc`'s tree (`anc` itself included)? One lookup in `res`'s
    /// compiled ancestors; a missing or remote `res` is in no tree but its own.
    pub(crate) fn in_tree(&self, res: &AgentId, anc: &AgentId) -> bool {
        res == anc
            || self
                .view(res)
                .is_some_and(|v| v.slot().node.above(anc, self.grants.t.ix(anc)))
    }

    /// Is `id` a live local agent (one position can be read for)?
    fn local(&self, id: &AgentId) -> bool {
        self.agents.get(id).is_some_and(|a| !a.is_remote())
    }

    /// THE HOT GATE, compiled: `caller` on `target` for a call, an update or a
    /// delete on [`Basis::Whole`]; `None` for an act that is not compiled (a
    /// create with a real id). Position (a call on the caller's own tree) is
    /// read off the target's ancestors; everything else is one entry lookup.
    pub(crate) fn compiled_act(
        &self,
        caller: &AgentId,
        act: &Act,
        target: &AgentId,
    ) -> Option<bool> {
        let Some(v) = self.view(target) else {
            // no slot: a missing target holds nothing, but a call on oneself is
            // position
            return match act {
                Act::Create { .. } => None,
                Act::Call(_) => Some(target == caller && self.local(caller)),
                _ => Some(false),
            };
        };
        let slot = v.slot();
        let names = &v.snap.names;
        let who = self.grants.t.ix(caller);
        let up = || slot.node.above(caller, who);
        let mine = || (target == caller || up()) && self.local(caller);
        // strictly below the caller: position updates (never a structure field) and deletes
        let below = || target != caller && up() && self.local(caller);
        let e = || who.and_then(|w| slot.by.get(&w));
        Some(match act {
            Act::Call(verb) => mine() || e().is_some_and(|e| e.call.get(names, verb)),
            Act::Update(f) => {
                (below() && !STRUCTURE.contains(&f.as_str()))
                    || e().is_some_and(|e| e.update.get(names, f))
            }
            Act::Delete => below() || e().is_some_and(|e| e.delete),
            Act::Create { .. } => return None,
        })
    }

    /// Every value of `slot` on [`Basis::Whole`], compiled.
    pub(crate) fn compiled_all(&self, caller: &AgentId, slot: Every, target: &AgentId) -> bool {
        let Some(v) = self.view(target) else {
            return false;
        };
        let s = v.slot();
        let who = self.grants.t.ix(caller);
        let e = who.and_then(|w| s.by.get(&w));
        match slot {
            Every::Verb => {
                ((target == caller || s.node.above(caller, who)) && self.local(caller))
                    || e.is_some_and(|e| e.call_all)
            }
            Every::Field => {
                (target != caller && s.node.above(caller, who) && self.local(caller))
                    || e.is_some_and(|e| e.update_all)
            }
        }
    }

    /// The highest level `caller` holds on `target`, compiled: `Own` in its
    /// tree, else its entry's, else `Nothing` (a missing or remote target too).
    pub(crate) fn compiled_held(&self, caller: &AgentId, target: &AgentId) -> Held {
        let Some(v) = self.view(target) else {
            return Held::Nothing;
        };
        let s = v.slot();
        let who = self.grants.t.ix(caller);
        if target == caller || s.node.above(caller, who) {
            return Held::Own;
        }
        who.and_then(|w| s.by.get(&w))
            .map_or(Held::Nothing, |e| e.held)
    }

    /// The principals whose lines name any of `ids` as a literal target (the
    /// index keeps a target whether it is registered or not), or force a `can` that does.
    pub(crate) fn line_holders(&self, ids: &[AgentId]) -> Vec<AgentId> {
        let c = self.grants.lock();
        let mut out: HashSet<AgentId> = HashSet::new();
        for id in ids {
            if let Some(ps) = c.by_target.get(id) {
                out.extend(ps.iter().cloned());
            }
        }
        // a forced line gives its holder nothing, so the index does not have it
        for (p, s) in &c.sets {
            if s.lines.iter().any(|l| forces_line_on(l, ids)) {
                out.insert(p.clone());
            }
        }
        out.into_iter().collect()
    }

    /// The live snapshot for a direct check between `ids`. A live local agent
    /// found in the window while its register is compiling (as in
    /// [`Self::view`]) waits for the writer lock once; otherwise no lock.
    fn published_for(&self, ids: [&AgentId; 2]) -> arc_swap::Guard<Arc<Snapshot>> {
        let t = &self.grants.t;
        let snap = t.snap.load();
        let ready = |s: &Snapshot| {
            ids.iter()
                .all(|id| t.ix(id).is_some_and(|ix| s.slot(ix).is_some()) || !self.local(id))
        };
        if ready(&snap) {
            return snap;
        }
        drop(snap);
        drop(self.grants.lock());
        t.snap.load()
    }

    /// The direct check (a create with a real id, the writer's written and wide
    /// bases): Cedar for `caller` on `basis`, then the cap, over the sets and
    /// entities published in the live snapshot, with no lock. Nothing is kept.
    pub(crate) fn capped_direct(
        &self,
        caller: &AgentId,
        act: &Act,
        target: &AgentId,
        basis: Basis,
    ) -> bool {
        let snap = self.published_for([caller, target]);
        let src = Published {
            t: &self.grants.t,
            snap: &snap,
        };
        Ask::new(&src, target).capped(caller, act, basis)
    }

    /// The `create` lines of `holder` whose target's tree holds `under` and
    /// whose `who` matches `new_id`, in `can` order: Cedar over `holder`'s
    /// `who` set and `under`'s entity, both published in the live snapshot,
    /// with no lock ([`Cedar::who_lines`]). A holder with no slot holds none.
    pub(crate) fn who_lines(&self, holder: &AgentId, under: &AgentId, new_id: &str) -> Vec<Line> {
        let snap = self.published_for([holder, under]);
        let src = Published {
            t: &self.grants.t,
            snap: &snap,
        };
        let Some(sets) = src.sets(holder) else {
            return Vec::new();
        };
        let ents = src.node(under).map(|n| n.entity.clone());
        let Ok(es) = Entities::from_entities(ents, None) else {
            return Vec::new();
        };
        src.cedar()
            .who_lines(sets, &es, holder, under, new_id)
            .into_iter()
            .filter_map(|i| sets.lines.get(i).cloned())
            .collect()
    }

    /// [`Self::capped_direct`] for every value of `slot`.
    pub(crate) fn capped_all_direct(
        &self,
        caller: &AgentId,
        slot: Every,
        target: &AgentId,
        basis: Basis,
    ) -> bool {
        let snap = self.published_for([caller, target]);
        let src = Published {
            t: &self.grants.t,
            snap: &snap,
        };
        Ask::new(&src, target).capped_all(caller, slot, basis)
    }
}

#[cfg(test)]
impl Kernel {
    /// `principal`'s own set on `basis` (no cap) allows `act` on `resource`.
    pub(crate) fn cedar_on(
        &self,
        principal: &AgentId,
        act: &Act,
        resource: &AgentId,
        basis: Basis,
    ) -> bool {
        let c = self.grants.lock();
        Ask::new(&*c, resource).one(principal, act, basis)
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
    pub(crate) fn cedar_all(
        &self,
        principal: &AgentId,
        slot: Every,
        resource: &AgentId,
        basis: Basis,
    ) -> bool {
        let c = self.grants.lock();
        Ask::new(&*c, resource).one_all(principal, slot, basis)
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
        let Some(es) = Ask::new(&*c, resource).es(principal) else {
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
        let ask = Ask::new(&*c, target);
        let call = |v: &str| ask.capped(caller, &Act::Call(v.to_string()), Basis::Whole);
        let update = |f: &str| ask.capped(caller, &Act::Update(f.to_string()), Basis::Whole);
        let all = (
            ask.capped_all(caller, Every::Verb, Basis::Whole),
            ask.capped_all(caller, Every::Field, Basis::Whole),
        );
        ask.held(caller, cands, &update, &call, all)
    }

    /// Every slot's entries, as `(principal, resource) -> entry`.
    pub(crate) fn grant_entries(&self) -> HashMap<(AgentId, AgentId), Entry> {
        let t = &self.grants.t;
        let who: HashMap<Ix, AgentId> = t
            .ids
            .iter()
            .map(|e| (*e.value(), e.key().clone()))
            .collect();
        let snap = t.snap.load();
        let mut out = HashMap::new();
        for s in snap.slots() {
            for (p, e) in &s.by {
                out.insert((who[p].clone(), who[&s.node.ix].clone()), (**e).clone());
            }
        }
        out
    }

    /// The live snapshot.
    pub(crate) fn grants_snapshot(&self) -> Arc<Snapshot> {
        self.grants.t.snap.load_full()
    }

    /// The handle of `id`, when it holds a node.
    pub(crate) fn grant_ix(&self, id: &AgentId) -> Option<Ix> {
        self.grants.t.ix(id)
    }
}

#[cfg(test)]
mod tests;
