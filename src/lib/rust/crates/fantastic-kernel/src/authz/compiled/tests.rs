//! The compiled grants against DIRECT CEDAR (#851): a differential property
//! test over random trees and `can` lines (U1), then the recompile triggers
//! one by one (U2–U6). The oracle builds every set and entity afresh from the
//! live tree and asks Cedar with the ancestor cap, as the gate did before the
//! table existed; nothing in it reads the table or the compiler, and it collects
//! its probe literals itself (not through `candidates_of`).

use super::*;
use crate::authz::solver::{Act, Basis, Cedar, Sets, Slot as Every};
use crate::authz::{parse_can, Level, What};
use crate::send::gate::{sample_id, Candidates, Held, PROBE};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

// ------------------------------------------------------------------ the oracle

/// Direct, uncached Cedar over the live tree.
struct Oracle<'k> {
    k: &'k Kernel,
    cedar: Cedar,
    sets: HashMap<AgentId, Option<Sets>>,
}

impl<'k> Oracle<'k> {
    fn new(k: &'k Kernel) -> Self {
        let cedar = Cedar::new();
        let sets = k
            .agents
            .iter()
            .map(|e| {
                let can = e
                    .meta
                    .read()
                    .expect("meta")
                    .get("can")
                    .cloned()
                    .unwrap_or(Value::Null);
                (e.key().clone(), cedar.sets(e.key(), can))
            })
            .collect();
        Self { k, cedar, sets }
    }

    fn agent(&self, id: &AgentId) -> Option<Arc<Agent>> {
        self.k.agents.get(id).map(|e| Arc::clone(&e))
    }

    /// The ancestors of `a`, as Cedar's closure: the walk stops at a missing or
    /// remote ancestor (its id kept) and before a repeat.
    fn chain(&self, a: &Agent) -> Vec<AgentId> {
        let mut chain: Vec<AgentId> = Vec::new();
        let mut next = a.parent_id.clone();
        while let Some(pid) = next {
            if pid == a.id || chain.contains(&pid) {
                break;
            }
            chain.push(pid.clone());
            match self.agent(&pid) {
                Some(p) if !p.is_remote() => next = p.parent_id.clone(),
                _ => break,
            }
        }
        chain
    }

    /// The gate's ancestor walk (the cap's agents).
    fn ancestors(&self, a: &Agent) -> Vec<AgentId> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut next = a.parent_id.clone();
        while let Some(pid) = next {
            if !seen.insert(pid.clone()) {
                break;
            }
            next = self.agent(&pid).and_then(|p| p.parent_id.clone());
            out.push(pid);
        }
        out
    }

    fn entity(&self, id: &AgentId) -> Option<cedar_policy::Entity> {
        let a = self.agent(id)?;
        if a.is_remote() {
            return None;
        }
        self.cedar.entity(&a, &self.chain(&a))
    }

    fn es(&self, p: &AgentId, r: &AgentId) -> Option<Entities> {
        let pe = self.entity(p)?;
        let v = if p == r {
            vec![pe]
        } else {
            vec![pe, self.entity(r)?]
        };
        Entities::from_entities(v, None).ok()
    }

    fn set(&self, p: &AgentId, basis: Basis) -> Option<&cedar_policy::PolicySet> {
        self.cedar
            .set_of(self.sets.get(p).and_then(Option::as_ref), basis)
    }

    fn one(&self, p: &AgentId, act: &Act, r: &AgentId, basis: Basis) -> bool {
        let (Some(ps), Some(es)) = (self.set(p, basis), self.es(p, r)) else {
            return false;
        };
        self.cedar.decide(ps, &es, p, act, r)
    }

    fn one_all(&self, p: &AgentId, slot: Every, r: &AgentId, basis: Basis) -> bool {
        let (Some(ps), Some(es)) = (self.set(p, basis), self.es(p, r)) else {
            return false;
        };
        self.cedar.decide_all(ps, &es, p, slot, r)
    }

    fn in_tree(&self, r: &AgentId, anc: &AgentId) -> bool {
        if r == anc {
            return true;
        }
        self.agent(r)
            .filter(|a| !a.is_remote())
            .is_some_and(|a| self.chain(&a).contains(anc))
    }

    fn cap_basis(basis: Basis) -> Basis {
        if basis == Basis::Wide {
            Basis::Wide
        } else {
            Basis::Whole
        }
    }

    fn capped(&self, p: &AgentId, act: &Act, t: &Agent, basis: Basis) -> bool {
        if t.is_remote() {
            return false;
        }
        if basis == Basis::Whole
            && matches!(act, Act::Call(_))
            && self.agent(p).is_some_and(|c| !c.is_remote())
            && self.in_tree(&t.id, p)
        {
            return true;
        }
        if !self.one(p, act, &t.id, basis) {
            return false;
        }
        let Some(c) = self.agent(p) else {
            return false;
        };
        let cap = Self::cap_basis(basis);
        self.ancestors(&c)
            .iter()
            .all(|a| self.in_tree(&t.id, a) || self.one(a, act, &t.id, cap))
    }

    fn all(&self, p: &AgentId, slot: Every, t: &Agent, basis: Basis) -> bool {
        if t.is_remote() || !self.one_all(p, slot, &t.id, basis) {
            return false;
        }
        let Some(c) = self.agent(p) else {
            return false;
        };
        let cap = Self::cap_basis(basis);
        self.ancestors(&c)
            .iter()
            .all(|a| self.in_tree(&t.id, a) || self.one_all(a, slot, &t.id, cap))
    }

    /// The probe literals of `ids`' bundles and lines, collected here from the
    /// live `can` (the gate's rules: `can` always a field, `*` always a who, a
    /// `*` value never a literal).
    fn candidates(&self, ids: &[AgentId]) -> Candidates {
        let mut c = Candidates::default();
        c.fields.insert("can".to_string());
        c.whos.insert("*".to_string());
        let named =
            |v: &[String]| -> Vec<String> { v.iter().filter(|x| *x != "*").cloned().collect() };
        for id in ids {
            let Some(a) = self.agent(id) else { continue };
            if let Some(b) = a.handler_module.as_deref() {
                c.bundles.insert(b.to_string());
            }
            let can = a
                .meta
                .read()
                .expect("meta")
                .get("can")
                .cloned()
                .unwrap_or(Value::Null);
            for l in crate::authz::solver::lines_of(&can) {
                match &l.level {
                    Level::Call(v) => c.verbs.extend(named(v)),
                    Level::Update(f) => c.fields.extend(named(f)),
                    Level::Create { who, what } => {
                        c.whos.extend(who.iter().cloned());
                        if let What::Bundles(m) = what {
                            for (b, fs) in m {
                                if b != "*" {
                                    c.bundles.insert(b.clone());
                                }
                                c.fields.extend(fs.keys().filter(|f| *f != "*").cloned());
                            }
                        }
                    }
                }
            }
        }
        c
    }

    fn held(&self, p: &AgentId, r: &AgentId) -> Held {
        let Some(t) = self.agent(r) else {
            return Held::Nothing;
        };
        if t.is_remote() {
            return Held::Nothing;
        }
        if self.in_tree(r, p) {
            return Held::Own;
        }
        let mut ids = vec![p.clone()];
        if let Some(c) = self.agent(p) {
            ids.extend(self.ancestors(&c));
        }
        let cands = self.candidates(&ids);
        let ok = |act: Act| self.capped(p, &act, &t, Basis::Whole);
        let creates = cands
            .bundles
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(PROBE))
            .any(|b| {
                cands.whos.iter().any(|w| {
                    ok(Act::Create {
                        bundle: b.to_string(),
                        new_id: sample_id(w),
                    })
                })
            });
        if creates {
            return Held::Create;
        }
        if self.all(p, Every::Field, &t, Basis::Whole)
            || cands.fields.iter().any(|f| ok(Act::Update(f.clone())))
        {
            return Held::Update;
        }
        if self.all(p, Every::Verb, &t, Basis::Whole)
            || cands.verbs.iter().any(|v| ok(Act::Call(v.clone())))
        {
            return Held::Call;
        }
        Held::Nothing
    }
}

// ------------------------------------------------------------------ fixtures

fn aid(s: &str) -> AgentId {
    AgentId::from(s)
}

/// A small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len())]
    }
    fn some<T: Clone>(&mut self, v: &[T]) -> Vec<T> {
        let n = 1 + self.below(2);
        (0..n).map(|_| self.pick(v).clone()).collect()
    }
}

const BUNDLES: [Option<&str>; 4] = [Some("b1"), Some("b2"), Some("b3"), None];

fn put(k: &Kernel, id: &str, bundle: Option<&str>, parent: Option<&str>, can: Option<Value>) {
    let mut meta = Map::new();
    if let Some(c) = can {
        meta.insert("can".to_string(), c);
    }
    k.register(Agent::new(
        aid(id),
        bundle.map(str::to_string),
        parent.map(aid),
        meta,
        PathBuf::from(format!("/tmp/{id}")),
        false,
    ));
}

/// A REMOTE agent (another kernel's, qualified `<guid>|<id>`) in the tree.
fn put_remote(k: &Kernel, id: &str) {
    let (guid, agent) = id.split_once('|').expect("a qualified id");
    k.register(Agent::remote(
        aid(id),
        crate::peers::RemoteRef {
            guid: guid.to_string(),
            agent_id: agent.to_string(),
            routes: Vec::new(),
        },
    ));
}

fn set_can(k: &Kernel, id: &str, can: Value) {
    k.edit_can(&aid(id), |c, _| {
        *c = can.as_object().cloned().unwrap_or_default();
        Ok(true)
    })
    .expect("agent exists");
}

/// A random legal `can` over `ids`: one to three lines, each checked alone.
fn random_can(rng: &mut Rng, ids: &[String]) -> Value {
    let mut m = Map::new();
    for _ in 0..=rng.below(3) {
        let target = if rng.below(5) == 0 {
            "$parent".to_string()
        } else {
            rng.pick(ids).clone()
        };
        let level = if target == "$parent" { 0 } else { rng.below(3) };
        let line = match level {
            0 => json!({"call": rng.some(&["v1", "v2", "v3", "*"])}),
            1 => json!({"update": rng.some(&["f1", "f2", "can", "*"])}),
            _ => {
                let who = rng.some(&["*", "a1", "x_*", "a*", "n_1"]);
                let what = if rng.below(3) == 0 {
                    json!("*")
                } else {
                    let mut w = Map::new();
                    for _ in 0..=rng.below(2) {
                        let mut fs = Map::new();
                        for _ in 0..rng.below(3) {
                            let f = *rng.pick(&["f1", "can", "*"]);
                            let v = if rng.below(2) == 0 {
                                json!("*")
                            } else {
                                json!("v")
                            };
                            fs.insert(f.to_string(), v);
                        }
                        w.insert(rng.pick(&["b1", "b2", "*"]).to_string(), Value::Object(fs));
                    }
                    Value::Object(w)
                };
                json!({"create": {"who": who, "what": what}})
            }
        };
        let one = json!({ target.clone(): line });
        if parse_can(&one).is_ok() {
            let v = one[&target].clone();
            m.insert(target, v);
        }
    }
    Value::Object(m)
}

fn ids_of(k: &Kernel) -> Vec<AgentId> {
    let mut v: Vec<AgentId> = k.agents.iter().map(|e| e.key().clone()).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn acts() -> Vec<Act> {
    let mut v: Vec<Act> = ["v1", "v2", "v3", PROBE, "zz"]
        .iter()
        .map(|s| Act::Call(s.to_string()))
        .collect();
    v.extend(
        [
            "f1",
            "f2",
            "can",
            "id",
            "parent",
            "handler_module",
            PROBE,
            "zz",
        ]
        .iter()
        .map(|s| Act::Update(s.to_string())),
    );
    v.push(Act::Delete);
    for (b, id) in [("b1", "a1"), ("b2", "x_9"), ("", "q_1"), ("b3", "n_1")] {
        v.push(Act::Create {
            bundle: b.to_string(),
            new_id: id.to_string(),
        });
    }
    v
}

/// EVERY answer the gate gives equals direct Cedar's, for every caller and
/// target (a missing caller and a missing target included).
fn check(k: &Kernel, at: &str) -> usize {
    let o = Oracle::new(k);
    let mut ids = ids_of(k);
    ids.push(aid("ghost"));
    let acts = acts();
    let mut n = 0;
    for c in &ids {
        for r in &ids {
            assert_eq!(k.held(c, r), o.held(c, r), "{at}: held {c:?} on {r:?}");
            assert_eq!(
                k.in_tree(r, c),
                o.in_tree(r, c),
                "{at}: in_tree {r:?} {c:?}"
            );
            let Some(t) = k.agents.get(r).map(|e| Arc::clone(&e)) else {
                continue;
            };
            for act in &acts {
                assert_eq!(
                    k.allowed(c, act, &t),
                    o.capped(c, act, &t, Basis::Whole),
                    "{at}: {c:?} {act:?} {r:?}"
                );
                n += 1;
            }
            for basis in [Basis::Written, Basis::Wide] {
                for act in [&acts[0], &acts[5], &acts[14]] {
                    assert_eq!(
                        k.capped_on(c, act, &t, basis),
                        o.capped(c, act, &t, basis),
                        "{at}: {c:?} {act:?} {r:?} on {basis:?}"
                    );
                }
            }
            for basis in [Basis::Whole, Basis::Written, Basis::Wide] {
                for slot in [Every::Verb, Every::Field] {
                    assert_eq!(
                        k.allowed_all(c, slot, &t, basis),
                        o.all(c, slot, &t, basis),
                        "{at}: {c:?} all {slot:?} {r:?} on {basis:?}"
                    );
                }
            }
        }
    }
    n
}

/// A random tree of `n` agents under one root, about half of them holding lines.
fn random_tree(rng: &mut Rng, n: usize) -> (Kernel, Vec<String>) {
    let k = Kernel::new();
    let ids: Vec<String> = (0..n).map(|i| format!("a{i}")).collect();
    put(&k, "a0", Some("kernel"), None, None);
    for i in 1..n {
        // depth stays small: a parent among the last few
        let lo = i.saturating_sub(4);
        let parent = ids[lo + rng.below(i - lo)].clone();
        put(&k, &ids[i], *rng.pick(&BUNDLES), Some(&parent), None);
    }
    for id in &ids {
        if rng.below(2) == 0 {
            set_can(&k, id, random_can(rng, &ids));
        }
    }
    (k, ids)
}

// ------------------------------------------------------------------ U1

/// U1: the table equals direct Cedar on random trees, after random `can`
/// edits, creates (with lines), deletes (orphaning children), replacing
/// registers and orphans adopted by a late parent.
#[test]
fn compiled_grants_equal_direct_cedar_on_random_trees() {
    let trees: u64 = std::env::var("GRANTS_DIFF_TREES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    // each tree on a thread of its own
    let checked: usize = std::thread::scope(|scope| {
        let runs: Vec<_> = (1..=trees)
            .map(|seed| scope.spawn(move || random_edits(seed)))
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("the tree's checks hold"))
            .sum()
    });
    assert!(checked > 0);
}

/// One random tree and its random edits, the table held to direct Cedar after each: how
/// many answers were compared.
fn random_edits(seed: u64) -> usize {
    let mut checked = 0;
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let n = 4 + rng.below(8);
    let (k, mut ids) = random_tree(&mut rng, n);
    checked += check(&k, &format!("seed {seed} built"));
    let mut extra = 0;
    for step in 0..8 {
        let at = format!("seed {seed} step {step}");
        match rng.below(8) {
            0 | 1 => {
                let id = rng.pick(&ids).clone();
                if !id.contains('|') && k.agents.contains_key(&aid(&id)) {
                    set_can(&k, &id, random_can(&mut rng, &ids));
                }
            }
            2 => {
                extra += 1;
                let id = format!("n_{extra}");
                let parent = rng.pick(&ids).clone();
                let can = (rng.below(2) == 0).then(|| random_can(&mut rng, &ids));
                put(&k, &id, *rng.pick(&BUNDLES), Some(&parent), can);
                ids.push(id);
            }
            3 => {
                let id = rng.pick(&ids[1..]).clone();
                k.unregister(&aid(&id));
            }
            4 => {
                let id = rng.pick(&ids[1..]).clone();
                if let Some(a) = k
                    .agents
                    .get(&aid(&id))
                    .filter(|a| !a.is_remote())
                    .map(|e| Arc::clone(&e))
                {
                    let can = a.meta.read().expect("meta").get("can").cloned();
                    let parent = a.parent_id.as_ref().map(|p| p.0.clone());
                    put(&k, &id, *rng.pick(&BUNDLES), parent.as_deref(), can);
                }
            }
            5 => {
                // a remote agent, and a local one naming it as parent (with
                // lines, so it caps and is capped through it)
                extra += 1;
                let (remote, child) = (format!("g{extra}|r"), format!("u_{extra}"));
                put_remote(&k, &remote);
                let can = Some(random_can(&mut rng, &ids));
                put(&k, &child, *rng.pick(&BUNDLES), Some(&remote), can);
                let grand = format!("w_{extra}");
                put(&k, &grand, *rng.pick(&BUNDLES), Some(&child), None);
                ids.push(remote);
                ids.push(child);
                ids.push(grand);
            }
            6 => {
                // A TREE RELOAD (`load_records`): the whole table goes with
                // the old tree, and a new one — some ids kept, some new, some
                // gone — compiles from nothing
                extra += 1;
                let keep: Vec<String> = ids
                    .iter()
                    .filter(|i| !i.contains('|') && rng.below(2) == 0)
                    .cloned()
                    .collect();
                k.grants_clear();
                put(&k, "a0", Some("kernel"), None, None);
                let mut fresh = vec!["a0".to_string()];
                for (i, id) in keep.iter().filter(|i| *i != "a0").enumerate() {
                    let parent = fresh[i.saturating_sub(2).min(fresh.len() - 1)].clone();
                    put(&k, id, *rng.pick(&BUNDLES), Some(&parent), None);
                    fresh.push(id.clone());
                }
                let id = format!("l_{extra}");
                put(&k, &id, Some("b1"), Some(rng.pick(&fresh).as_str()), None);
                fresh.push(id);
                for id in &fresh {
                    if rng.below(2) == 0 {
                        set_can(&k, id, random_can(&mut rng, &fresh));
                    }
                }
                ids = fresh;
            }
            _ => {
                extra += 1;
                let (child, parent) = (format!("o_{extra}"), format!("m_{extra}"));
                put(&k, &child, Some("b1"), Some(&parent), None);
                checked += check(&k, &format!("{at} orphan"));
                let under = rng.pick(&ids).clone();
                put(&k, &parent, Some("b2"), Some(&under), None);
                ids.push(child);
                ids.push(parent);
            }
        }
        checked += check(&k, &at);
    }
    checked
}

// ------------------------------------------------------------------ U2–U6

/// The chain t → mid → x, with p elsewhere under the root.
fn small() -> Kernel {
    let k = Kernel::new();
    put(&k, "root", Some("kernel"), None, None);
    put(&k, "t", Some("b1"), Some("root"), None);
    put(&k, "mid", Some("b1"), Some("t"), None);
    put(&k, "x", Some("b1"), Some("mid"), None);
    put(&k, "home", Some("b2"), Some("root"), None);
    put(&k, "p", Some("b2"), Some("home"), None);
    k
}

fn agent(k: &Kernel, id: &str) -> Arc<Agent> {
    k.agents
        .get(&aid(id))
        .map(|e| Arc::clone(&e))
        .expect("agent")
}

fn may(k: &Kernel, c: &str, verb: &str, t: &str) -> bool {
    k.allowed(&aid(c), &Act::Call(verb.to_string()), &agent(k, t))
}

/// U2: an edit is seen by the very next call; two racing edits of one `can`
/// end at the last one written.
#[test]
fn an_edit_is_seen_by_the_next_call_and_racing_edits_end_at_the_last() {
    let k = small();
    set_can(&k, "home", json!({"t": {"call": ["*"]}}));
    assert!(!may(&k, "p", "go", "x"));
    set_can(&k, "p", json!({"t": {"call": ["go"]}}));
    assert!(may(&k, "p", "go", "x"));
    assert!(!may(&k, "p", "stop", "x"));
    set_can(&k, "p", json!({}));
    assert!(!may(&k, "p", "go", "x"));
    // two writers race on p's can
    let k = Arc::new(k);
    std::thread::scope(|s| {
        for verb in ["go", "stop"] {
            let k = Arc::clone(&k);
            s.spawn(move || {
                for _ in 0..40 {
                    set_can(&k, "p", json!({"t": {"call": [verb]}}));
                }
            });
        }
    });
    let last = agent(&k, "p")
        .meta
        .read()
        .expect("meta")
        .get("can")
        .cloned()
        .expect("can");
    let verb = last["t"]["call"][0].as_str().expect("verb").to_string();
    assert!(may(&k, "p", &verb, "x"), "the last written can: {last}");
    check(&k, "after the race");
}

/// U2 under stress (#1066): the race of U2 repeated round after round. A
/// compile reads `p`'s `can` twice (its sets, then its probe literals); a write
/// landing between the two reads used to leave the view on the other writer's
/// verb, and the last writer's recompile skipped it as unchanged. Every round
/// must end at the last written `can`.
#[test]
fn racing_edits_end_at_the_last_written_can_round_after_round() {
    let k = small();
    set_can(&k, "home", json!({"t": {"call": ["*"]}}));
    let k = Arc::new(k);
    for round in 0..100 {
        std::thread::scope(|s| {
            for verb in ["go", "stop"] {
                let k = Arc::clone(&k);
                s.spawn(move || {
                    for _ in 0..20 {
                        set_can(&k, "p", json!({"t": {"call": [verb]}}));
                    }
                });
            }
        });
        let last = agent(&k, "p")
            .meta
            .read()
            .expect("meta")
            .get("can")
            .cloned()
            .expect("can");
        let verb = last["t"]["call"][0].as_str().expect("verb");
        let other = if verb == "go" { "stop" } else { "go" };
        assert!(
            may(&k, "p", verb, "x"),
            "round {round}: the last written can: {last}"
        );
        assert!(
            !may(&k, "p", other, "x"),
            "round {round}: the other writer's verb: {last}"
        );
    }
    check(&k, "after the rounds");
}

/// U3: a deleted principal's id created again without lines holds nothing;
/// no entry is keyed by it.
#[test]
fn a_reused_id_inherits_no_grant() {
    let k = small();
    set_can(&k, "home", json!({"t": {"update": ["*"]}}));
    set_can(&k, "p", json!({"t": {"update": ["f1"]}}));
    assert_eq!(k.held(&aid("p"), &aid("x")), Held::Update);
    k.unregister(&aid("p"));
    assert!(k.grant_entries().keys().all(|(p, _)| p.as_str() != "p"));
    put(&k, "p", Some("b2"), Some("home"), None);
    assert_eq!(k.held(&aid("p"), &aid("x")), Held::Nothing);
    assert!(!may(&k, "p", "go", "x"));
    assert!(k.grant_entries().keys().all(|(p, _)| p.as_str() != "p"));
    check(&k, "reused id");
}

/// U4: a child registered before its parent answers from its partial chain,
/// and from the whole one once the parent arrives.
#[test]
fn an_orphan_is_compiled_again_when_its_parent_arrives() {
    let k = small();
    set_can(&k, "home", json!({"t": {"call": ["*"]}}));
    set_can(&k, "p", json!({"t": {"call": ["go"]}}));
    put(&k, "kid", Some("b1"), Some("late"), None);
    assert!(!may(&k, "p", "go", "kid"));
    check(&k, "orphan");
    put(&k, "late", Some("b1"), Some("mid"), None);
    assert!(may(&k, "p", "go", "kid"));
    assert!(k.in_tree(&aid("kid"), &aid("t")));
    check(&k, "adopted");
}

/// U5: a replacing register with another bundle flips a create line that
/// selects by bundle.
#[test]
fn a_replacing_register_recompiles_a_bundle_selection() {
    let k = small();
    set_can(
        &k,
        "home",
        json!({"t": {"create": {"who": ["*"], "what": "*"}}}),
    );
    set_can(
        &k,
        "p",
        json!({"t": {"create": {"who": ["*"], "what": {"b1": {}}}}}),
    );
    assert!(may(&k, "p", "go", "x"));
    assert!(k.allowed(&aid("p"), &Act::Delete, &agent(&k, "x")));
    put(&k, "x", Some("b2"), Some("mid"), None);
    assert!(!may(&k, "p", "go", "x"));
    assert!(!k.allowed(&aid("p"), &Act::Delete, &agent(&k, "x")));
    check(&k, "replaced");
}

/// U6: readers racing a recompile never see a torn or missing answer: each
/// read is one version's (`go` is held under both `can`s the writer flips
/// between, so it is never refused; the level is always one of the two).
#[test]
fn a_reader_racing_a_recompile_sees_one_version() {
    let k = Arc::new(small());
    set_can(&k, "home", json!({"t": {"update": ["*"]}}));
    let a = json!({"t": {"call": ["go"]}});
    let b = json!({"t": {"update": ["f1"]}});
    set_can(&k, "p", a.clone());
    assert_eq!(k.held(&aid("p"), &aid("x")), Held::Call);
    set_can(&k, "p", b.clone());
    assert_eq!(k.held(&aid("p"), &aid("x")), Held::Update);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..4 {
            let (k, stop) = (Arc::clone(&k), &stop);
            s.spawn(move || {
                let x = agent(&k, "x");
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    assert!(
                        k.allowed(&aid("p"), &Act::Call("go".into()), &x),
                        "go refused mid-recompile"
                    );
                    let h = k.held(&aid("p"), &aid("x"));
                    assert!(h == Held::Call || h == Held::Update, "torn: {h:?}");
                }
            });
        }
        for i in 0..200 {
            set_can(&k, "p", if i % 2 == 0 { a.clone() } else { b.clone() });
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

// ------------------------------------------------------------------ #860

/// #860: the ancestor check is one set lookup at any depth. A deep chain's
/// leaf holds every ancestor interned; a remote tail and a missing parent sit
/// beside the set; a late parent rebuilds and joins it.
#[test]
fn the_ancestor_check_is_one_lookup_at_any_depth() {
    const DEPTH: usize = 1500;
    let k = Kernel::new();
    put(&k, "d0", Some("kernel"), None, None);
    for i in 1..=DEPTH {
        put(
            &k,
            &format!("d{i}"),
            Some("b1"),
            Some(&format!("d{}", i - 1)),
            None,
        );
    }
    let leaf = aid(&format!("d{DEPTH}"));
    let snap = k.grants_snapshot();
    let node = &snap
        .slot(k.grant_ix(&leaf).expect("leaf interned"))
        .expect("leaf slot")
        .node;
    assert_eq!(node.up.len(), DEPTH);
    assert!(node.rest.is_empty());
    for i in 0..DEPTH {
        let anc = aid(&format!("d{i}"));
        assert!(node.up.contains(&k.grant_ix(&anc).expect("interned")));
        assert!(k.in_tree(&leaf, &anc), "d{i} above the leaf");
        assert!(!k.in_tree(&anc, &leaf), "the leaf above d{i}");
    }
    put(&k, "side", Some("b1"), Some("d0"), None);
    assert!(!k.in_tree(&leaf, &aid("side")));
    put_remote(&k, "g1|r");
    put(&k, "u", Some("b1"), Some("g1|r"), None);
    put(&k, "w", Some("b1"), Some("u"), None);
    assert!(k.in_tree(&aid("w"), &aid("u")));
    assert!(k.in_tree(&aid("w"), &aid("g1|r")));
    put(&k, "o", Some("b1"), Some("gone"), None);
    assert!(k.in_tree(&aid("o"), &aid("gone")));
    assert!(!k.in_tree(&aid("o"), &aid("d0")));
    put(&k, "gone", Some("b1"), Some("d0"), None);
    assert!(k.in_tree(&aid("o"), &aid("gone")));
    assert!(k.in_tree(&aid("o"), &aid("d0")));
    assert!(k.in_tree(&leaf, &aid("d1")));
}

/// #860: a grant change publishes a new snapshot. A reader holding the old one
/// keeps reading the old answers; a slot the change does not reach is shared.
#[test]
fn a_grant_change_swaps_the_snapshot_and_an_old_one_keeps_its_answers() {
    let k = small();
    set_can(&k, "home", json!({"t": {"update": ["*"]}}));
    set_can(&k, "p", json!({"t": {"call": ["go"]}}));
    let (p, x, home) = (
        k.grant_ix(&aid("p")).expect("p"),
        k.grant_ix(&aid("x")).expect("x"),
        k.grant_ix(&aid("home")).expect("home"),
    );
    let before = k.grants_snapshot();
    set_can(&k, "p", json!({"t": {"update": ["f1"]}}));
    let after = k.grants_snapshot();
    assert!(!Arc::ptr_eq(&before, &after));
    let held = |s: &Snapshot| s.slot(x).and_then(|sl| sl.by.get(&p)).map(|e| e.held);
    assert_eq!(held(&before), Some(Held::Call));
    assert_eq!(held(&after), Some(Held::Update));
    let go = |s: &Snapshot| {
        s.slot(x)
            .and_then(|sl| sl.by.get(&p))
            .is_some_and(|e| e.call.get(&s.names, "go"))
    };
    assert!(go(&before));
    assert!(std::ptr::eq(
        before.slot(home).expect("home before"),
        after.slot(home).expect("home after")
    ));
    assert_eq!(k.held(&aid("p"), &aid("x")), Held::Update);
    // a `can` written with no change publishes nothing
    set_can(&k, "p", json!({"t": {"update": ["f1"]}}));
    assert!(Arc::ptr_eq(&after, &k.grants_snapshot()));
}

/// #860: a freed index comes back under a new generation: the old handle
/// finds no slot, the new one finds its own.
#[test]
fn a_freed_index_is_reused_under_a_new_generation() {
    let k = small();
    let old = k.grant_ix(&aid("p")).expect("p");
    k.unregister(&aid("p"));
    assert_eq!(k.grant_ix(&aid("p")), None);
    put(&k, "q", Some("b2"), Some("home"), None);
    let q = k.grant_ix(&aid("q")).expect("q");
    assert_eq!(q.index(), old.index());
    assert_ne!(q, old);
    let snap = k.grants_snapshot();
    assert!(snap.slot(old).is_none());
    assert!(snap.slot(q).is_some());
    check(&k, "reused index");
}

fn create(id: &str) -> Act {
    Act::Create {
        bundle: "b1".to_string(),
        new_id: id.to_string(),
    }
}

/// #860: a create with a new id resolves its `who` `like` pattern in Cedar
/// over the sets and entities the live snapshot publishes, with no writer
/// lock: it answers while this thread holds that lock.
#[test]
fn a_like_pattern_create_resolves_via_the_prebuilt_set_with_no_writer_lock() {
    let k = small();
    set_can(
        &k,
        "home",
        json!({"t": {"create": {"who": ["*"], "what": "*"}}}),
    );
    set_can(
        &k,
        "p",
        json!({"t": {"create": {"who": ["gbr_*"], "what": "*"}}}),
    );
    let x = agent(&k, "x");
    let (tx, rx) = std::sync::mpsc::channel();
    let writer = k.grants.lock();
    std::thread::scope(|s| {
        let (k, x) = (&k, &x);
        s.spawn(move || {
            let p = aid("p");
            let answers = (
                k.allowed(&p, &create("gbr_7f3a"), x),
                k.allowed(&p, &create("zed_7f3a"), x),
                k.allowed_written(&p, &create("gbr_1"), x),
                k.allowed_written(&p, &create("zed_1"), x),
            );
            tx.send(answers).expect("send");
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(20));
        drop(writer);
        assert_eq!(
            got.expect("the create answered while the writer lock was held"),
            (true, false, true, false)
        );
    });
    check(&k, "like pattern");
}

/// #860: a snapshot swap publishes the Cedar sets it was compiled with: a
/// `can` change, a rebuild and a lost line each publish the principal's new
/// set, and a reader of the old snapshot keeps asking Cedar with the old one.
#[test]
fn a_snapshot_swap_rebuilds_the_cedar_set() {
    let k = small();
    let gbr = json!({"t": {"create": {"who": ["gbr_*"], "what": "*"}}});
    let zed = json!({"t": {"create": {"who": ["zed_*"], "what": "*"}}});
    set_can(
        &k,
        "home",
        json!({"t": {"create": {"who": ["*"], "what": "*"}}}),
    );
    set_can(&k, "p", gbr.clone());
    let p = k.grant_ix(&aid("p")).expect("p");
    let sets = |s: &Snapshot| s.slot(p).and_then(|sl| sl.sets.clone());
    let before = k.grants_snapshot();
    set_can(&k, "p", zed.clone());
    let after = k.grants_snapshot();
    let (old, new) = (
        sets(&before).expect("old set"),
        sets(&after).expect("new set"),
    );
    assert!(!Arc::ptr_eq(&old, &new));
    assert_eq!((&old.can, &new.can), (&gbr, &zed));
    let x = aid("x");
    let ask = |s: &Snapshot, id: &str| {
        let src = Published {
            t: &k.grants.t,
            snap: s,
        };
        Ask::new(&src, &x).capped(&aid("p"), &create(id), Basis::Whole)
    };
    assert!(
        ask(&before, "gbr_1") && !ask(&before, "zed_1"),
        "the old snapshot keeps its set"
    );
    assert!(
        !ask(&after, "gbr_1") && ask(&after, "zed_1"),
        "the new snapshot asks the new set"
    );
    assert!(k.allowed(&aid("p"), &create("zed_1"), &agent(&k, "x")));
    // a replacing register rebuilds every slot: the set is built again from the live can
    put(&k, "mid", Some("b1"), Some("t"), None);
    let rebuilt = sets(&k.grants_snapshot()).expect("rebuilt set");
    assert!(!Arc::ptr_eq(&rebuilt, &new));
    assert_eq!(rebuilt.can, zed);
    // a principal that loses every line publishes no set
    set_can(&k, "p", json!({}));
    assert!(sets(&k.grants_snapshot()).is_none());
    assert!(!k.allowed(&aid("p"), &create("zed_1"), &agent(&k, "x")));
    check(&k, "swapped sets");
}

/// #860: which `create` lines force fields at a create is Cedar's: each line's
/// tree and `who` (a literal id, a `gbr_*` prefix, `*`) from the holder's
/// published `who` set, with no writer lock; a new id no line names, or a
/// parent outside every line's tree, picks none.
#[test]
fn the_forced_fields_pick_resolves_who_through_cedar() {
    let k = small();
    set_can(
        &k,
        "p",
        json!({
            "t": {"create": {"who": ["gbr_*"], "what": {"b1": {"color": "red"}}}},
            "mid": {"create": {"who": ["lit_1"], "what": {"b1": {"size": "big"}}}},
            "x": {"create": {"who": ["*"], "what": {"*": {"tag": "any"}}}},
        }),
    );
    let forced = |parent: &str, id: &str| -> Vec<(String, Value)> {
        let mut out: Vec<(String, Value)> =
            crate::lifecycle::matching_create_lines(&k, &aid("p"), &aid(parent), "b1", id)
                .into_iter()
                .flat_map(|(_, what)| match what {
                    What::Bundles(m) => m.into_values().flatten().collect::<Vec<_>>(),
                    What::All => Vec::new(),
                })
                .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };
    let kv = |k: &str, v: &str| (k.to_string(), json!(v));
    let writer = k.grants.lock();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        let forced = &forced;
        s.spawn(move || {
            tx.send((
                forced("x", "gbr_9"),
                forced("x", "lit_1"),
                forced("x", "zed_1"),
                forced("mid", "zed_1"),
                forced("mid", "gbr_9"),
                forced("home", "gbr_9"),
            ))
            .expect("send");
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(20));
        drop(writer);
        let (prefix, literal, star, none, upper, outside) =
            got.expect("the pick answered while the writer lock was held");
        assert_eq!(
            prefix,
            vec![kv("color", "red"), kv("tag", "any")],
            "gbr_* and * under x"
        );
        assert_eq!(
            literal,
            vec![kv("size", "big"), kv("tag", "any")],
            "lit_1 and * under x"
        );
        assert_eq!(star, vec![kv("tag", "any")], "only * under x");
        assert!(none.is_empty(), "no line on mid's tree names zed_1");
        assert_eq!(upper, vec![kv("color", "red")], "gbr_* on t reaches mid");
        assert!(outside.is_empty(), "home is in no line's tree");
    });
    // a bundle no line selects picks none, whatever the id
    assert!(
        crate::lifecycle::matching_create_lines(&k, &aid("p"), &aid("mid"), "b2", "lit_1")
            .is_empty()
    );
    // the lines come back in `can` order, as the holder's `who` set indexes them
    let lines = k.who_lines(&aid("p"), &aid("x"), "lit_1");
    let targets: Vec<&Target> = lines.iter().map(|l| &l.target).collect();
    assert_eq!(
        targets,
        vec![&Target::Id("mid".to_string()), &Target::Id("x".to_string())]
    );
}
