//! THE CALL GATE — the caller's lines and the ancestor cap (grant model v9).
//!
//! The trust boundary is WHO ORIGINATED the send. The operator (origin `None`:
//! the in-process shell, the cold boot, kernel bookkeeping) is never checked.
//! Identity comes only from dispatch: a send made inside an agent's handler, or a
//! task it spawned, is that agent's. An AGENT send passes only when the CALLER's
//! own `can` lines allow it (its own tree it reaches by position) and every
//! ancestor of the caller whose tree does not hold the target allows it too. The
//! target keeps no list of callers. A denial on a target the caller holds
//! nothing on is the unknown answer, byte-identical to a missing id; on one it
//! sees, `not_allowed` naming what its lines lack ([`Kernel::lacks`]).

use super::*;
use crate::authz::solver::{lines_of, Act, Basis, Slot};
use crate::authz::{Level, What};
use std::collections::BTreeSet;

/// What a caller holds on a target, lowest first (for reflect, ps, watch and
/// [`Kernel::holds`]; never for handing out lines). `Own`: the target is in the
/// caller's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Held {
    /// Nothing: the target answers as an unknown agent.
    Nothing,
    /// Some verbs.
    Call,
    /// Some fields (and every verb).
    Update,
    /// Creating under it (and the agents it selects).
    Create,
    /// The caller's own tree.
    Own,
}

/// A value no line names: a create probe with it is allowed only where every
/// bundle is.
pub(crate) const PROBE: &str = "\u{1}probe";

/// An id a `who` pattern selects: a trailing `*` becomes a sentinel character,
/// which only a pattern with that prefix (or `*`) matches.
pub(crate) fn sample_id(who: &str) -> String {
    match who.strip_suffix('*') {
        Some(prefix) => format!("{prefix}\u{1}"),
        None => who.to_string(),
    }
}

/// The literals a level probe tries: the verbs, fields, bundles and `who`
/// patterns named in a set of agents' lines, plus those agents' own bundles
/// (proto `reflect_in`). `can` is always a field candidate and `*` always a
/// `who` candidate.
#[derive(Debug, Default)]
pub(crate) struct Candidates {
    pub(crate) verbs: BTreeSet<String>,
    pub(crate) fields: BTreeSet<String>,
    pub(crate) bundles: BTreeSet<String>,
    pub(crate) whos: BTreeSet<String>,
}

impl Candidates {
    /// Add one agent's bundle and the literals of its lines.
    fn add(&mut self, a: &Agent) {
        if let Some(b) = a.handler_module.as_deref() {
            self.bundles.insert(b.to_string());
        }
        let can = a
            .meta
            .read()
            .expect("meta lock poisoned")
            .get("can")
            .cloned()
            .unwrap_or(Value::Null);
        let named =
            |v: &[String]| -> Vec<String> { v.iter().filter(|x| *x != "*").cloned().collect() };
        for l in lines_of(&can) {
            match &l.level {
                Level::Call(v) => self.verbs.extend(named(v)),
                Level::Update(f) => self.fields.extend(named(f)),
                Level::Create { who, what } => {
                    self.whos.extend(who.iter().cloned());
                    if let What::Bundles(m) = what {
                        for (b, fs) in m {
                            if b != "*" {
                                self.bundles.insert(b.clone());
                            }
                            self.fields.extend(fs.keys().filter(|f| *f != "*").cloned());
                        }
                    }
                }
            }
        }
    }
}

impl Kernel {
    /// `a`'s ancestors, root-ward: its parent first, the root last. A loop in
    /// the parent links ends the walk.
    pub(crate) fn ancestor_chain(&self, a: &Agent) -> Vec<AgentId> {
        let mut out: Vec<AgentId> = Vec::new();
        let mut seen: HashSet<AgentId> = HashSet::new();
        let mut next = a.parent_id.clone();
        while let Some(pid) = next {
            if !seen.insert(pid.clone()) {
                break;
            }
            next = self.agents.get(&pid).and_then(|p| p.parent_id.clone());
            out.push(pid);
        }
        out
    }

    /// May `caller` do `act` on `target`? Cedar for the caller, then the cap:
    /// Cedar for every ancestor of the caller whose tree does not hold the
    /// target. The root holds every agent in its tree, so it is always skipped
    /// and needs no lines. A remote target is refused for every agent caller: no
    /// line can name one.
    ///
    /// A create, when the root's record says `position_creates: false`, is checked on the
    /// caller's written lines only: position (its own tree) creates nothing, so even under
    /// itself it needs a create line naming the bundle.
    pub(crate) fn allowed(&self, caller: &AgentId, act: &Act, target: &Agent) -> bool {
        let basis = if matches!(act, Act::Create { .. }) && !self.position_creates() {
            Basis::Written
        } else {
            Basis::Whole
        };
        self.capped_on(caller, act, target, basis)
    }

    /// Does position (an agent's own tree) let it create? The root's record says, by
    /// `position_creates` (true when absent): a product that wants every create to go by a
    /// create line sets it false in its blueprint.
    pub(crate) fn position_creates(&self) -> bool {
        self.root()
            .and_then(|r| {
                r.record()
                    .meta
                    .get("position_creates")
                    .and_then(serde_json::Value::as_bool)
            })
            .unwrap_or(true)
    }

    /// [`Self::allowed`] with the caller's written lines only (no position);
    /// every capping ancestor is still checked by its whole set. The writer check
    /// uses it: a writer hands out only what its written lines give.
    pub(crate) fn allowed_written(&self, caller: &AgentId, act: &Act, target: &Agent) -> bool {
        self.capped_on(caller, act, target, Basis::Written)
    }

    /// The one cap check: `caller` on `basis`, then every ancestor of it whose
    /// tree does not hold `target`. [`Basis::Whole`] calls, updates and deletes
    /// read the COMPILED grants ([`crate::authz::compiled`]); a create with a
    /// real id and the writer's [`Basis::Written`] / [`Basis::Wide`] ask Cedar
    /// directly. [`Basis::Wide`] is the writer check's for a `call`/`update`
    /// line on a literal id: that line reaches the target's whole tree, so a
    /// hold on the target node alone (`$parent`, a create line's selection) never
    /// covers it, for the writer or for a capping ancestor.
    pub(crate) fn capped_on(
        &self,
        caller: &AgentId,
        act: &Act,
        target: &Agent,
        basis: Basis,
    ) -> bool {
        if target.is_remote() {
            return false;
        }
        if basis == Basis::Whole {
            if let Some(d) = self.compiled_act(caller, act, &target.id) {
                return d;
            }
        }
        self.capped_direct(caller, act, &target.id, basis)
    }

    /// Is every value of `slot` allowed to `caller` on `target`, capped like
    /// [`Self::allowed`]? Compiled on [`Basis::Whole`], direct otherwise.
    pub(crate) fn allowed_all(
        &self,
        caller: &AgentId,
        slot: Slot,
        target: &Agent,
        basis: Basis,
    ) -> bool {
        if target.is_remote() {
            return false;
        }
        if basis == Basis::Whole {
            return self.compiled_all(caller, slot, &target.id);
        }
        self.capped_all_direct(caller, slot, &target.id, basis)
    }

    /// May `caller` call `verb` on `target`? The public form of
    /// [`Self::allowed`] with a call. A missing target answers `false`.
    pub fn may_call(&self, caller: &AgentId, verb: &str, target: &AgentId) -> bool {
        let Some(t) = self.agents.get(target).map(|e| Arc::clone(&e)) else {
            return false;
        };
        self.allowed(caller, &Act::Call(verb.to_string()), &t)
    }

    /// Does `caller` hold at least `level` on `target`? The solver's decision
    /// ([`Self::held`]) as a plain call for bundles: it knows agents and levels
    /// only, never what a bundle keeps for them. The operator (`None`) holds
    /// everything; a missing or remote target holds `Nothing`.
    pub fn holds(&self, caller: Option<&AgentId>, level: Held, target: &AgentId) -> bool {
        match caller {
            None => true,
            Some(c) => self.held(c, target) >= level,
        }
    }

    /// The probe candidates of `ids`' lines and bundles (missing ids add
    /// nothing).
    pub(crate) fn candidates_of(&self, ids: &[AgentId]) -> Candidates {
        let mut c = Candidates::default();
        c.fields.insert("can".to_string());
        c.whos.insert("*".to_string());
        for id in ids {
            if let Some(a) = self.agents.get(id).map(|e| Arc::clone(&e)) {
                c.add(&a);
            }
        }
        c
    }

    /// The highest level `caller` holds on `target` (for reflect, ps and watch;
    /// never for handing out lines). `Own` when the target is in the caller's
    /// tree; otherwise the highest level a probe of the literals in the caller's
    /// and its ancestors' lines finds, compiled. A target with no entity (a
    /// missing id, a remote id) is `Nothing`.
    pub(crate) fn held(&self, caller: &AgentId, target: &AgentId) -> Held {
        self.compiled_held(caller, target)
    }

    /// The probe candidates for `caller`: the literals of its own and its
    /// ancestors' lines (proto `reflect_local`). Built on each ask: cold callers
    /// only (a reflect, a create's refusal); the gate reads compiled answers.
    pub(crate) fn candidates_for(&self, caller: &AgentId) -> Candidates {
        let mut ids = vec![caller.clone()];
        if let Some(c) = self.agents.get(caller).map(|e| Arc::clone(&e)) {
            ids.extend(self.ancestor_chain(&c));
        }
        self.candidates_of(&ids)
    }

    /// Is `caller` told that `target` exists when an act on it is refused (owner
    /// decision on #783: the asker holds a line on it or on its parent)? It holds
    /// anything on the target ([`Self::held`]), or the target is its sibling and
    /// it holds anything on their parent (a `$parent` line names that one node).
    /// Only the wording of a refusal reads it: never what a line allows, reflect,
    /// ps or watch. A missing or remote target is never covered.
    pub(crate) fn covers(&self, caller: &AgentId, target: &AgentId) -> bool {
        if self.held(caller, target) != Held::Nothing {
            return true;
        }
        let Some(t) = self.agents.get(target).map(|e| Arc::clone(&e)) else {
            return false;
        };
        let Some(parent) = t.parent_id.as_ref().filter(|_| !t.is_remote()) else {
            return false;
        };
        let sibling = self
            .agents
            .get(caller)
            .is_some_and(|c| c.parent_id.as_ref() == Some(parent));
        sibling && self.held(caller, parent) != Held::Nothing
    }

    /// The ids `caller`'s own `can` lines name and reach (#1292), in record order,
    /// each once: a literal id as written, a `$parent` line as its parent's id (when
    /// it has one); a line that holds nothing is left out. Only the caller's own lines: what its ancestors hold is not its to
    /// call by name. Read off the caller alone, never the target, so naming them
    /// in a refusal says nothing about the id that was refused.
    pub(crate) fn reach_of(&self, caller: &AgentId) -> Vec<String> {
        let Some(me) = self.agents.get(caller).map(|e| Arc::clone(&e)) else {
            return Vec::new();
        };
        let can = me
            .meta
            .read()
            .expect("meta lock poisoned")
            .get("can")
            .cloned()
            .unwrap_or(Value::Null);
        let mut ids: Vec<String> = Vec::new();
        for line in lines_of(&can) {
            let (target, id) = match line.target {
                crate::authz::Target::Id(t) => (AgentId::from(t.as_str()), t),
                crate::authz::Target::Parent => match me.parent_id.as_ref() {
                    Some(p) => (
                        p.clone(),
                        crate::refusal::text("unknown_agent.reach_parent", &[("id", p.as_str())]),
                    ),
                    None => continue,
                },
            };
            // a line that reaches nothing (an ancestor's cap cut it, or its id is
            // gone) is not offered: the text names only what a call would reach
            if self.held(caller, &target) == Held::Nothing {
                continue;
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }

    /// THE UNKNOWN ANSWER to `caller` for the address `shown`: for an agent, the
    /// one whose text names the ids it reaches ([`Self::reach_of`],
    /// [`crate::refusal::unknown_agent_reaching`]); for the operator (`None`), the
    /// plain one. Every place that answers an agent "no such agent" for an id it
    /// named answers through here, so a missing id and a hidden one stay the same
    /// bytes.
    pub fn unknown_to(&self, caller: Option<&AgentId>, shown: &str) -> Value {
        match caller {
            Some(c) => crate::refusal::unknown_agent_reaching(shown, &self.reach_of(c)),
            None => crate::refusal::unknown_agent(shown),
        }
    }

    /// `refused` as `caller` reads it: a hint that sends the call to the root (an unknown
    /// tree verb's, a kernel verb's) stays only for a caller that reaches the root. Any
    /// other reply is untouched.
    pub(crate) fn root_hint_for(
        &self,
        caller: Option<&AgentId>,
        target: &AgentId,
        mut refused: Value,
    ) -> Value {
        let to_root = match refused.get("reason").and_then(Value::as_str) {
            Some(crate::refusal::NOT_HERE) => true,
            Some(crate::refusal::UNHANDLED) => matches!(
                refused.get("verb").and_then(Value::as_str),
                Some("create" | "update" | "delete")
            ),
            _ => false,
        };
        let Some(caller) = caller.filter(|_| to_root) else {
            return refused;
        };
        if self.root().is_some_and(|r| self.covers(caller, &r.id)) {
            return refused;
        }
        if refused.get("hint").is_some() {
            refused["hint"] = Value::String(crate::refusal::text(
                "unknown_verb.hint",
                &[("agent", target.as_str())],
            ));
        }
        refused
    }

    /// May `origin` receive the outcome of execution `execution_id`, joining it
    /// on `target`? Returns a denial, or None.
    ///
    /// Joining hands back ANOTHER caller's result verbatim, so only the agent that
    /// started the execution (its ledger row's originator) joins it, and the
    /// operator (no origin) joins any. Every other joiner gets the unknown answer
    /// for the target.
    pub(super) fn join_denial(
        self: &Arc<Self>,
        origin: &Option<AgentId>,
        execution_id: i64,
        target: &Arc<Agent>,
    ) -> Option<Value> {
        let joiner = origin.as_ref()?;
        match self.ledger.originator(execution_id) {
            Some(Some(o)) if &o == joiner => None,
            // the plain answer: the joiner passed the gate on the target, so the
            // ids it reaches would only name the target back to it
            _ => Some(crate::refusal::unknown_agent(target.id.as_str())),
        }
    }

    /// The call gate for an agent-originated send: `sender` may call `verb` on
    /// `target` when its lines and the ancestor cap allow it
    /// ([`Self::allowed`]). Returns the refusal when it is refused
    /// ([`Self::lacks`]), else `None`. A remote target is always refused to an
    /// agent: no line can name one.
    pub(crate) fn gate(
        &self,
        sender_id: &AgentId,
        verb: &str,
        target: &Arc<Agent>,
    ) -> Option<Value> {
        if self.allowed(sender_id, &Act::Call(verb.to_string()), target) {
            return None;
        }
        Some(
            self.lacks(sender_id, &target.id, target.id.as_str(), verb, || {
                crate::refusal::text(
                    "gate.lacks.call",
                    &[("verb", &fantastic_bundle::quote_str(verb))],
                )
            }),
        )
    }

    /// THE ONE REFUSAL of an act `caller`'s lines do not hold on `target`
    /// (`shown` is the address the caller used). A caller that does not cover
    /// the target ([`Self::covers`]; a missing or remote one included) gets the
    /// unknown answer for `shown`, byte-identical to a missing id. One that does gets
    /// `not_allowed` naming `arg` (the verb, the field, what a create lacked):
    /// `<caller> <what> <target>`, and whom to ask. `what` is a kernel text
    /// (`gate.lacks.*` in `refusal/res/refusals.txt`); the frame and the hint are
    /// `gate.lacks` and `gate.lacks.hint`.
    pub(crate) fn lacks(
        &self,
        caller: &AgentId,
        target: &AgentId,
        shown: &str,
        arg: &str,
        what: impl FnOnce() -> String,
    ) -> Value {
        if !self.covers(caller, target) {
            return self.unknown_to(Some(caller), shown);
        }
        let t = fantastic_bundle::quote_str(target.as_str());
        crate::refusal::not_allowed(
            arg,
            crate::refusal::text(
                "gate.lacks",
                &[
                    ("caller", &fantastic_bundle::quote_str(caller.as_str())),
                    ("what", &what()),
                    ("target", &t),
                ],
            ),
            crate::refusal::text("gate.lacks.hint", &[("target", &t)]),
        )
    }

    /// The refusal of a CALL of `verb` the gate denied `caller` on `target`
    /// (`shown` is the address used). Not covered ([`Self::covers`]): the unknown
    /// answer. Covered, and the
    /// target does not answer `verb` at all: the answer its dispatch gives (a
    /// kernel verb off the root `not_here`; an agent with no bundle here its
    /// handler refusal; else `unknown verb`, listing only the verbs the caller may
    /// call). Seen and answered: `not_allowed` with `arg` the verb.
    pub(crate) fn call_denial(
        &self,
        caller: &AgentId,
        verb: &str,
        target: &Arc<Agent>,
        shown: &str,
    ) -> Value {
        if !self.covers(caller, &target.id) {
            return self.unknown_to(Some(caller), shown);
        }
        let on_root = target.parent_id.is_none();
        if is_kernel_verb(verb) && !on_root {
            let refused = crate::refusal::not_here(verb, target.id.as_str());
            return self.root_hint_for(Some(caller), &target.id, refused);
        }
        let bundle = target
            .handler_module
            .as_deref()
            .and_then(|hm| self.bundles.get(hm));
        if bundle.is_none() && !on_root {
            return match target.handler_module.as_deref() {
                None => no_handler_module_refusal(target.id.as_str(), verb),
                Some(hm) => not_installed_refusal(target.id.as_str(), hm, verb),
            };
        }
        let dynamic = bundle
            .as_ref()
            .map(|b| b.dynamic_verbs(target, self))
            .unwrap_or_default();
        let lists = crate::reflect::verb_lists(target, bundle.as_deref());
        let names = crate::verbs::names(&lists, &dynamic);
        if !names.contains(&verb) {
            let callable: Vec<&str> = names
                .into_iter()
                .filter(|n| self.allowed(caller, &Act::Call((*n).to_string()), target))
                .collect();
            let refused = crate::verbs::unknown_verb(target.id.as_str(), &json!(verb), &callable);
            return self.root_hint_for(Some(caller), &target.id, refused);
        }
        self.lacks(caller, &target.id, shown, verb, || {
            crate::refusal::text(
                "gate.lacks.call",
                &[("verb", &fantastic_bundle::quote_str(verb))],
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::refusal::text;

    /// Each denial text renders the words the gate built in code before (#760).
    #[test]
    fn the_denial_texts_render_the_words_the_code_built() {
        let lacks = |what: String| {
            text(
                "gate.lacks",
                &[("caller", "'a'"), ("what", &what), ("target", "'b'")],
            )
        };
        let cases = [
            (
                text("gate.lacks.call", &[("verb", "'ping'")]),
                "'a' holds no call 'ping' on 'b'",
            ),
            (
                text("gate.lacks.create_as", &[("bundle", "'x'"), ("id", "'y'")]),
                "'a' holds no create of 'x' as 'y' under 'b'",
            ),
            (
                text("gate.lacks.create", &[("bundle", "'x'")]),
                "'a' holds no create of 'x' under 'b'",
            ),
            (text("gate.lacks.delete", &[]), "'a' holds no delete of 'b'"),
            (
                text("gate.lacks.update_key", &[("key", "'k'")]),
                "'a' holds no update 'k' on 'b'",
            ),
            (text("gate.lacks.update", &[]), "'a' holds no update on 'b'"),
        ];
        for (what, want) in cases {
            assert_eq!(lacks(what), want);
        }
        assert_eq!(
            text("gate.lacks.hint", &[("target", "'b'")]),
            "your lines on 'b' do not hold it; ask whoever holds a wider line"
        );
    }
}
