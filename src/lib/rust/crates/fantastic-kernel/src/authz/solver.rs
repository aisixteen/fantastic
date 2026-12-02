//! The solver index (grant model v9, #754): every local agent as a Cedar entity,
//! and each principal's `can` lines as its own Cedar policy set.
//!
//! - The entity is `Agent in [Agent] {id, bundle, parent?}`: `id` is an attribute
//!   because `like` needs a string, `bundle` is `handler_module` as stored (`""`
//!   for a bare agent), and the parents set is `{parent_id}`.
//! - A principal's set is the GENERIC policies (position, never upward, structure)
//!   followed by the policies its lines generate. The `written` set is the same
//!   without the position permit: what its record holds, for the writer check.
//!   The `wide` set keeps only the written lines that reach a target's whole
//!   tree: a handed-out `call`/`update` line on a literal id reaches that id's
//!   whole tree, so only such a hold may justify it.
//! - A request is decided against TWO entities, its principal's and its
//!   resource's, each carrying its whole ancestor chain as parents: the tree is
//!   its own transitive closure, so nothing is computed across agents and a new
//!   agent costs its own chain, never a rebuild of every entity. The entities are
//!   cached per agent (`Kernel::register` adds one, `Kernel::unregister` drops
//!   one); a principal's sets are rebuilt when its live `meta["can"]` differs
//!   from the value they were built from. One global set is never built.

use super::line::{parse_can, Level, Line, Target, What};
use crate::agent::{Agent, AgentId};
use crate::kernel::Kernel;
use cedar_policy::{
    Authorizer, Context, Decision, Entities, Entity, EntityId, EntityTypeName, EntityUid,
    PolicySet, Request, RestrictedExpression,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;

/// The Cedar schema of the grant model. The entities are built by the kernel in
/// this shape alone ([`Kernel::grant_entity`]), so a request is not validated
/// against it at run time; the tests check that every entity conforms.
#[cfg(test)]
pub(crate) const SCHEMA: &str = r#"
entity Agent in [Agent] { id: String, bundle: String, parent?: Agent };
action call appliesTo { principal: Agent, resource: Agent, context: { verb: String } };
action update appliesTo { principal: Agent, resource: Agent, context: { field: String } };
action create appliesTo { principal: Agent, resource: Agent, context: { bundle: String, new_id: String } };
action delete appliesTo { principal: Agent, resource: Agent };
"#;

/// Position: every agent calls every verb on its own tree.
const POSITION: &str =
    "permit(principal, action == Action::\"call\", resource) when { resource in principal };\n";

/// The structure of a record: set once, by `create_agent`, never updated
/// ([`FORBIDS`] names the same three).
pub(crate) const STRUCTURE: [&str; 3] = ["id", "parent", "handler_module"];

/// Never upward (nothing changes or deletes its own record or an ancestor's), and
/// structure ([`STRUCTURE`] are not fields).
const FORBIDS: &str = "forbid(principal, action in [Action::\"update\", Action::\"delete\"], resource) when { principal in resource };\n\
forbid(principal, action == Action::\"update\", resource) when { [\"id\",\"parent\",\"handler_module\"].contains(context.field) };\n";

/// The GENERIC policies every principal's set starts with: position, never
/// upward, structure.
pub(crate) fn generic() -> String {
    format!("{POSITION}{FORBIDS}")
}

/// One act a principal asks for on a resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Act {
    /// Call one verb.
    Call(String),
    /// Change one field.
    Update(String),
    /// Create an agent of `bundle` with id `new_id` under the resource.
    Create {
        /// The new agent's bundle (`""` for a bare agent).
        bundle: String,
        /// The new agent's id.
        new_id: String,
    },
    /// Delete the resource.
    Delete,
}

/// Which of a principal's sets a check reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Basis {
    /// GENERIC + its lines: what a call is checked against.
    Whole,
    /// Its lines without position: what a writer holds.
    Written,
    /// Its written lines that reach a target's whole tree: no `$parent` line,
    /// and a `create` line only when its `who` is `*` and its bundles are
    /// unconstrained (on bundle `*` only, for `update`). What a writer holds
    /// for handing out a `call` or `update` line on a literal id.
    Wide,
}

/// The slot a partial evaluation leaves unknown: `cedar_all` answers whether every
/// value of it is allowed (a `*` slot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// The verb of a `call`.
    Verb,
    /// The field of an `update`.
    Field,
}

/// The solver index the kernel keeps beside its agents.
pub(crate) struct Index {
    /// Per local agent whose chain reaches the root: its entity (every ancestor
    /// a parent) and its ancestors, root-ward ([`GrantEntity`]).
    pub(crate) ents: HashMap<AgentId, Arc<GrantEntity>>,
    /// Per principal: the `can` its set was built from, and GENERIC + its lines.
    pub(crate) per: HashMap<AgentId, (Value, PolicySet)>,
    /// Per principal: the same lines without the position permit (the writer
    /// check holds only what is written).
    pub(crate) written: HashMap<AgentId, (Value, PolicySet)>,
    /// Per principal: the written lines that reach a whole tree ([`Basis::Wide`]).
    pub(crate) wide: HashMap<AgentId, (Value, PolicySet)>,
    /// Per principal, per resource: the decisions made, each with what it asked
    /// ([`Asked`]) and on which basis. A decision is a pure function of the
    /// principal's set and the two entities, so it holds until the principal's
    /// sets are rebuilt (its entry goes) or the tree changes (every entry goes).
    pub(crate) decisions: HashMap<AgentId, Decisions>,
    /// How many decisions [`Self::decisions`] holds; past [`DECISIONS_HELD`] it
    /// starts over.
    pub(crate) decided: usize,
    /// Bumped whenever decisions are forgotten: a decision evaluated across a bump
    /// is not kept.
    pub(crate) generation: u64,
    /// Per caller: the probe candidates of [`Kernel::held`] (the literals of its
    /// own and its ancestors' lines), with the chain and the `can` of each agent
    /// on it they were built from. Reused while every `can` on the chain is the
    /// one it was built from; cleared at every register or unregister (a new
    /// chain, a new bundle).
    pub(crate) cands: HashMap<AgentId, CandEntry>,
    /// GENERIC only: the set of a principal with no lines.
    pub(crate) base: PolicySet,
    /// The Cedar authorizer.
    authorizer: Authorizer,
    /// `Agent`.
    agent_type: EntityTypeName,
    /// `Action::"call"`, `"update"`, `"create"`, `"delete"`.
    actions: [EntityUid; 4],
}

/// One principal's decisions: per resource, each basis and ask with its answer.
pub(crate) type Decisions = HashMap<AgentId, Vec<(Basis, Asked, bool)>>;

/// What one decision asked: an act, or every value of a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Asked {
    /// [`Kernel::cedar_on`]'s act.
    Act(Act),
    /// [`Kernel::cedar_all`]'s slot.
    All(Slot),
}

/// The decisions the index keeps before it starts over: a bound on what a
/// stream of distinct asks (a create per fresh id) can hold.
const DECISIONS_HELD: usize = 1 << 16;

/// One agent's grant entity: `Agent in [every ancestor] {id, bundle, parent?}`,
/// the closure written out, and the same ancestors as ids.
pub(crate) struct GrantEntity {
    /// The Cedar entity.
    pub(crate) entity: Entity,
    /// Its ancestors, root-ward (the parent first).
    pub(crate) chain: Vec<AgentId>,
}

/// One caller's cached probe candidates ([`Index::cands`]).
pub(crate) struct CandEntry {
    /// The caller and its ancestors, root-ward, each with the `can` the
    /// candidates were built from.
    pub(crate) chain: Vec<(AgentId, Value)>,
    /// The candidates.
    pub(crate) cands: Arc<crate::send::gate::Candidates>,
}

/// A Cedar string literal: `\`, `"` and control characters escaped.
fn q(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `[..].contains(attr)`, or no condition when the list holds `*`.
fn in_list(attr: &str, v: &[String]) -> Option<String> {
    if v.iter().any(|x| x == "*") {
        return None;
    }
    let items: Vec<String> = v.iter().map(|x| q(x)).collect();
    Some(format!("[{}].contains({attr})", items.join(",")))
}

/// `attr like who` for any `who`, or no condition when `who` holds `*`.
fn who_cond(attr: &str, who: &[String]) -> Option<String> {
    if who.iter().any(|x| x == "*") {
        return None;
    }
    if who.is_empty() {
        return Some("false".to_string());
    }
    let items: Vec<String> = who
        .iter()
        .map(|w| format!("{attr} like {}", q(w)))
        .collect();
    Some(format!("({})", items.join(" || ")))
}

/// One permit of `principal` for `action` on `scope`, when every condition holds.
fn permit(principal: &str, action: &str, scope: &str, conds: Vec<Option<String>>) -> String {
    let c: Vec<String> = conds.into_iter().flatten().collect();
    let when = if c.is_empty() {
        String::new()
    } else {
        format!(" when {{ {} }}", c.join(" && "))
    };
    format!(
        "permit(principal == Agent::{}, action == Action::\"{action}\", {scope}){when};\n",
        q(principal)
    )
}

/// The lines of a record's `can`: none when it is absent or outside the legal
/// shape (a record is refused at the write, so a bad `can` here holds nothing).
pub(crate) fn lines_of(can: &Value) -> Vec<Line> {
    if can.is_null() {
        return Vec::new();
    }
    parse_can(can).unwrap_or_default()
}

/// The policies `principal`'s lines generate (GENERIC not included).
pub(crate) fn line_policies(principal: &str, lines: &[Line]) -> String {
    let mut s = String::new();
    for l in lines {
        match (&l.target, &l.level) {
            (Target::Parent, Level::Call(verbs)) => {
                s += &permit(
                    principal,
                    "call",
                    "resource",
                    vec![
                        Some("principal has parent && resource == principal.parent".to_string()),
                        in_list("context.verb", verbs),
                    ],
                );
            }
            // `$parent` is call level only: the shape check refuses the rest
            (Target::Parent, _) => {}
            (Target::Id(t), Level::Call(verbs)) => {
                let scope = format!("resource in Agent::{}", q(t));
                s += &permit(
                    principal,
                    "call",
                    &scope,
                    vec![in_list("context.verb", verbs)],
                );
            }
            (Target::Id(t), Level::Update(fields)) => {
                let scope = format!("resource in Agent::{}", q(t));
                s += &permit(
                    principal,
                    "update",
                    &scope,
                    vec![in_list("context.field", fields)],
                );
                // `update` includes `call` on every verb
                s += &permit(principal, "call", &scope, vec![]);
            }
            (Target::Id(t), Level::Create { who, what }) => {
                s += &create_policies(principal, t, who, what);
            }
        }
    }
    s
}

/// The policies of `principal`'s lines that reach a target's whole tree
/// ([`Basis::Wide`]; GENERIC not included).
///
/// - `call`/`update` on a literal id: as [`line_policies`];
/// - `$parent`: none (it names one node);
/// - `create`: only with `who` `*`, and then for every bundle (`what: "*"` or a
///   `*` bundle key; only the `*` bundle's freed fields for `update`). A line
///   selecting some ids or some bundles holds single agents, never a tree.
pub(crate) fn wide_policies(principal: &str, lines: &[Line]) -> String {
    let mut s = String::new();
    for l in lines {
        match (&l.target, &l.level) {
            (Target::Parent, _) => {}
            (Target::Id(_), Level::Call(_) | Level::Update(_)) => {
                s += &line_policies(principal, std::slice::from_ref(l));
            }
            (Target::Id(t), Level::Create { who, what }) => {
                if !who.iter().any(|w| w == "*") {
                    continue;
                }
                let every = match what {
                    What::All => what.clone(),
                    What::Bundles(m) => match m.get("*") {
                        Some(fs) => What::Bundles([("*".to_string(), fs.clone())].into()),
                        None => continue,
                    },
                };
                s += &create_policies(principal, t, &["*".to_string()], &every);
            }
        }
    }
    s
}

/// The policies one `create` line on `t` generates.
///
/// - `create` anywhere in `t`'s tree, for the bundles of `what` and the ids of `who`;
/// - `call` (every verb) and `delete` on the agents strictly under `t` it selects:
///   a create line gives nothing on `t` itself;
/// - `update` of the fields each bundle of `what` frees (`"*"`) on those agents.
///   A forced field is never updatable, and `can` only when `what` frees it;
/// - no generated permit ever covers a bare agent (`bundle != ""`).
fn create_policies(principal: &str, t: &str, who: &[String], what: &What) -> String {
    let scope = format!("resource in Agent::{}", q(t));
    let below = Some(format!("resource != Agent::{}", q(t)));
    let names: Option<Vec<String>> = match what {
        What::All => None,
        What::Bundles(m) if m.contains_key("*") => None,
        What::Bundles(m) => Some(m.keys().cloned().collect()),
    };
    let bundle_in = |attr: &str| names.as_ref().and_then(|n| in_list(attr, n));
    let not_bare = |attr: &str| Some(format!("{attr} != \"\""));
    let mut s = permit(
        principal,
        "create",
        &scope,
        vec![
            bundle_in("context.bundle"),
            who_cond("context.new_id", who),
            not_bare("context.bundle"),
        ],
    );
    for action in ["call", "delete"] {
        s += &permit(
            principal,
            action,
            &scope,
            vec![
                below.clone(),
                bundle_in("resource.bundle"),
                who_cond("resource.id", who),
                not_bare("resource.bundle"),
            ],
        );
    }
    match what {
        What::All => {
            s += &permit(
                principal,
                "update",
                &scope,
                vec![
                    below.clone(),
                    who_cond("resource.id", who),
                    not_bare("resource.bundle"),
                ],
            );
        }
        What::Bundles(m) => {
            for (bundle, fields) in m {
                let freed: Vec<String> = fields
                    .iter()
                    .filter(|(_, v)| v.as_str() == Some("*"))
                    .map(|(f, _)| f.clone())
                    .collect();
                if freed.is_empty() {
                    continue;
                }
                let bundle_is = if bundle == "*" {
                    None
                } else {
                    Some(format!("resource.bundle == {}", q(bundle)))
                };
                s += &permit(
                    principal,
                    "update",
                    &scope,
                    vec![
                        below.clone(),
                        bundle_is,
                        in_list("context.field", &freed),
                        who_cond("resource.id", who),
                        not_bare("resource.bundle"),
                    ],
                );
            }
        }
    }
    s
}

/// A policy set from generated text; a text that does not parse is a programming
/// error, logged, and holds nothing.
fn parse_set(text: &str) -> PolicySet {
    text.parse().unwrap_or_else(|e| {
        eprintln!("  [kernel] grant policies do not parse: {e}");
        PolicySet::new()
    })
}

/// The string `v` as a Cedar value.
fn s(v: &str) -> RestrictedExpression {
    RestrictedExpression::new_string(v.to_string())
}

impl Index {
    /// An empty index: no entities yet (each is built at its agent's register).
    pub(crate) fn new() -> Self {
        let action = |n: &str| -> EntityUid {
            EntityUid::from_type_name_and_id(
                EntityTypeName::from_str("Action").expect("Action is a type name"),
                EntityId::new(n),
            )
        };
        Index {
            ents: HashMap::new(),
            decisions: HashMap::new(),
            decided: 0,
            generation: 0,
            per: HashMap::new(),
            written: HashMap::new(),
            wide: HashMap::new(),
            cands: HashMap::new(),
            base: parse_set(&generic()),
            authorizer: Authorizer::new(),
            agent_type: EntityTypeName::from_str("Agent").expect("Agent is a type name"),
            actions: [
                action("call"),
                action("update"),
                action("create"),
                action("delete"),
            ],
        }
    }

    /// The entity uid of agent `id`.
    fn uid(&self, id: &str) -> EntityUid {
        EntityUid::from_type_name_and_id(self.agent_type.clone(), EntityId::new(id))
    }

    /// The entity of `a` with `chain` (its ancestors, root-ward) as its parents:
    /// the closure the tree gives, written out.
    fn entity(&self, a: &Agent, chain: &[AgentId]) -> Option<Entity> {
        let mut attrs: HashMap<String, RestrictedExpression> = HashMap::with_capacity(3);
        attrs.insert("id".to_string(), s(a.id.as_str()));
        attrs.insert(
            "bundle".to_string(),
            s(a.handler_module.as_deref().unwrap_or("")),
        );
        if let Some(p) = &a.parent_id {
            attrs.insert(
                "parent".to_string(),
                RestrictedExpression::new_entity_uid(self.uid(p.as_str())),
            );
        }
        let parents: HashSet<EntityUid> = chain.iter().map(|id| self.uid(id.as_str())).collect();
        Entity::new(self.uid(a.id.as_str()), attrs, parents)
            .map_err(|e| eprintln!("  [kernel] agent {} is no grant entity: {e}", a.id.as_str()))
            .ok()
    }

    /// Rebuild `principal`'s two sets from `can`.
    fn build_sets(&mut self, principal: &AgentId, can: Value) {
        let lines = lines_of(&can);
        let text = line_policies(principal.as_str(), &lines);
        let per = if lines.is_empty() {
            self.base.clone()
        } else {
            parse_set(&format!("{}{text}", generic()))
        };
        let written = parse_set(&format!("{FORBIDS}{text}"));
        let wide = parse_set(&format!(
            "{FORBIDS}{}",
            wide_policies(principal.as_str(), &lines)
        ));
        if let Some(gone) = self.decisions.remove(principal) {
            self.decided -= gone.values().map(Vec::len).sum::<usize>();
        }
        self.generation += 1;
        self.per.insert(principal.clone(), (can.clone(), per));
        self.written
            .insert(principal.clone(), (can.clone(), written));
        self.wide.insert(principal.clone(), (can, wide));
    }

    /// Forget every decision: the tree changed.
    pub(crate) fn forget_decisions(&mut self) {
        self.decisions.clear();
        self.decided = 0;
        self.generation += 1;
    }

    /// The decision made before on `principal` asking `asked` of `resource` on
    /// `basis`, if any.
    fn decided(&self, principal: &AgentId, resource: &AgentId, basis: Basis, asked: &Asked) -> Option<bool> {
        self.decisions
            .get(principal)?
            .get(resource)?
            .iter()
            .find(|(b, a, _)| *b == basis && a == asked)
            .map(|(_, _, d)| *d)
    }

    /// Keep one decision.
    fn keep(&mut self, principal: &AgentId, resource: &AgentId, basis: Basis, asked: Asked, d: bool) {
        if self.decided >= DECISIONS_HELD {
            self.forget_decisions();
        }
        self.decisions
            .entry(principal.clone())
            .or_default()
            .entry(resource.clone())
            .or_default()
            .push((basis, asked, d));
        self.decided += 1;
    }

    /// The set `principal` is checked against on `basis`: for [`Basis::Whole`]
    /// its own, or the base when it has none.
    pub(crate) fn set_of(&self, principal: &AgentId, basis: Basis) -> Option<&PolicySet> {
        match basis {
            Basis::Whole => Some(self.per.get(principal).map_or(&self.base, |(_, ps)| ps)),
            Basis::Written => self.written.get(principal).map(|(_, ps)| ps),
            Basis::Wide => self.wide.get(principal).map(|(_, ps)| ps),
        }
    }

    /// Does `ps` allow `principal` to do `act` on `resource`, over `es` (the two
    /// ends' entities, [`Kernel::request_entities`])?
    pub(crate) fn decide(
        &self,
        ps: &PolicySet,
        es: &Entities,
        principal: &AgentId,
        act: &Act,
        resource: &AgentId,
    ) -> bool {
        let (i, ctx) = match act {
            Act::Call(v) => (0, Context::from_pairs([("verb".to_string(), s(v))])),
            Act::Update(f) => (1, Context::from_pairs([("field".to_string(), s(f))])),
            Act::Create { bundle, new_id } => (
                2,
                Context::from_pairs([
                    ("bundle".to_string(), s(bundle)),
                    ("new_id".to_string(), s(new_id)),
                ]),
            ),
            Act::Delete => (3, Ok(Context::empty())),
        };
        let Ok(ctx) = ctx else { return false };
        let Ok(req) = Request::new(
            self.uid(principal.as_str()),
            self.actions[i].clone(),
            self.uid(resource.as_str()),
            ctx,
            None,
        ) else {
            return false;
        };
        self.authorizer
            .is_authorized(&req, ps, es)
            .decision()
            == Decision::Allow
    }

    /// Does `ps` allow `principal` every value of `slot` on `resource`? A partial
    /// evaluation with the verb (`call`) or the field (`update`) unknown.
    pub(crate) fn decide_all(
        &self,
        ps: &PolicySet,
        es: &Entities,
        principal: &AgentId,
        slot: Slot,
        resource: &AgentId,
    ) -> bool {
        let (i, key) = match slot {
            Slot::Verb => (0, "verb"),
            Slot::Field => (1, "field"),
        };
        let Ok(ctx) =
            Context::from_pairs([(key.to_string(), RestrictedExpression::new_unknown(key))])
        else {
            return false;
        };
        let Ok(req) = Request::new(
            self.uid(principal.as_str()),
            self.actions[i].clone(),
            self.uid(resource.as_str()),
            ctx,
            None,
        ) else {
            return false;
        };
        self.authorizer
            .is_authorized_partial(&req, ps, es)
            .decision()
            == Some(Decision::Allow)
    }
}

impl Kernel {
    /// `a`'s ancestors, root-ward, and whether the chain is whole: it ends at the
    /// root or at a remote agent (never an entity, so the closure stops there,
    /// its id still an ancestor). A missing ancestor or a loop leaves it partial.
    fn grant_chain(&self, a: &Agent) -> (Vec<AgentId>, bool) {
        let mut chain: Vec<AgentId> = Vec::new();
        let mut next = a.parent_id.clone();
        while let Some(pid) = next {
            if pid == a.id || chain.contains(&pid) {
                return (chain, false);
            }
            let Some(p) = self.agents.get(&pid).map(|e| Arc::clone(&e)) else {
                chain.push(pid);
                return (chain, false);
            };
            chain.push(pid);
            if p.is_remote() {
                return (chain, true);
            }
            next = p.parent_id.clone();
        }
        (chain, true)
    }

    /// The grant entity of local agent `a`, built from the live tree; `None` for a
    /// remote agent (never an entity). The second value: whether the chain is
    /// whole, so the entity may be cached.
    fn build_grant_entity(&self, ix: &Index, a: &Agent) -> Option<(Arc<GrantEntity>, bool)> {
        if a.is_remote() {
            return None;
        }
        let (chain, whole) = self.grant_chain(a);
        let entity = ix.entity(a, &chain)?;
        Some((Arc::new(GrantEntity { entity, chain }), whole))
    }

    /// Cache `a`'s grant entity at its register (under the index's write lock): a
    /// fresh id adds its own entry only; an id that replaces a live agent
    /// (`replaced`) or one already cached drops every entry and every decision,
    /// since a chain through it may have changed.
    pub(crate) fn index_agent(&self, ix: &mut Index, a: &Agent, replaced: bool) {
        if replaced || ix.ents.contains_key(&a.id) {
            ix.ents.clear();
            ix.forget_decisions();
        }
        if let Some((e, true)) = self.build_grant_entity(ix, a) {
            ix.ents.insert(a.id.clone(), e);
        }
    }

    /// The grant entity of agent `id`: the cached one, else built (and cached when
    /// its chain is whole). `None` for a missing or remote agent.
    pub(crate) fn grant_entity(&self, id: &AgentId) -> Option<Arc<GrantEntity>> {
        self.grant_entity_whole(id).map(|(e, _)| e)
    }

    /// [`Self::grant_entity`] and whether its chain is whole (a cached entity
    /// always is). The build runs under the index's write lock from the agent
    /// LIVE at that moment, never from one read before the lock: a register or
    /// unregister of `id` in between would otherwise get an entity of the old
    /// agent cached over the new one's.
    fn grant_entity_whole(&self, id: &AgentId) -> Option<(Arc<GrantEntity>, bool)> {
        if let Some(e) = self.authz.read().expect("authz index poisoned").ents.get(id) {
            return Some((Arc::clone(e), true));
        }
        let mut ix = self.authz.write().expect("authz index poisoned");
        if let Some(e) = ix.ents.get(id) {
            return Some((Arc::clone(e), true));
        }
        let a = self.agents.get(id).map(|e| Arc::clone(&e))?;
        let (e, whole) = self.build_grant_entity(&ix, &a)?;
        if whole {
            ix.ents.insert(id.clone(), Arc::clone(&e));
        }
        Some((e, whole))
    }

    /// The entities one request is decided over: its principal's and its
    /// resource's, and whether both chains are whole (a decision over a partial
    /// chain is not kept: a later register of the missing ancestor is a fresh id
    /// and forgets nothing). `None` when either is missing or remote (no entity:
    /// the check answers `false`).
    pub(crate) fn request_entities(&self, principal: &AgentId, resource: &AgentId) -> Option<(Entities, bool)> {
        let (p, p_whole) = self.grant_entity_whole(principal)?;
        let (es, whole) = if principal == resource {
            (vec![p.entity.clone()], p_whole)
        } else {
            let (r, r_whole) = self.grant_entity_whole(resource)?;
            (vec![p.entity.clone(), r.entity.clone()], p_whole && r_whole)
        };
        Entities::from_entities(es, None)
            .map_err(|e| eprintln!("  [kernel] grant entities do not build: {e}"))
            .ok()
            .map(|es| (es, whole))
    }

    /// Bring `principal`'s sets up to date: rebuilt when its live `can` differs
    /// from the one they were built from.
    fn refresh_authz(&self, principal: &AgentId) {
        let Some(live) = self.agents.get(principal).map(|e| Arc::clone(&e)) else {
            return;
        };
        {
            let ix = self.authz.read().expect("authz index poisoned");
            let meta = live.meta.read().expect("meta lock poisoned");
            let can = meta.get("can").unwrap_or(&Value::Null);
            if ix.per.get(principal).is_some_and(|(built, _)| built == can) {
                return;
            }
        }
        let can = live
            .meta
            .read()
            .expect("meta lock poisoned")
            .get("can")
            .cloned()
            .unwrap_or(Value::Null);
        let mut ix = self.authz.write().expect("authz index poisoned");
        if ix.per.get(principal).map(|(built, _)| built) != Some(&can) {
            ix.build_sets(principal, can);
        }
    }

    /// Does `principal`'s own set (GENERIC + its lines) allow `act` on `resource`?
    /// No ancestor cap: that is the gate's. A principal or resource with no entity
    /// (a missing id, a remote id) answers `false`.
    #[cfg(test)]
    pub(crate) fn cedar(&self, principal: &AgentId, act: &Act, resource: &AgentId) -> bool {
        self.cedar_on(principal, act, resource, Basis::Whole)
    }

    /// [`Self::cedar`] against `principal`'s written set: its lines only, no
    /// position.
    #[cfg(test)]
    pub(crate) fn cedar_written(&self, principal: &AgentId, act: &Act, resource: &AgentId) -> bool {
        self.cedar_on(principal, act, resource, Basis::Written)
    }

    /// Does `principal`'s set on `basis` allow `act` on `resource`? No ancestor
    /// cap: that is the gate's. A principal or resource with no entity (a missing
    /// id, a remote id) answers `false`.
    pub(crate) fn cedar_on(
        &self,
        principal: &AgentId,
        act: &Act,
        resource: &AgentId,
        basis: Basis,
    ) -> bool {
        self.decide_on(principal, resource, basis, Asked::Act(act.clone()))
    }

    /// Is every value of `slot` allowed to `principal` on `resource` (a `*` slot)?
    /// A partial evaluation with the verb or the field unknown, against the
    /// principal's set on `basis`.
    pub(crate) fn cedar_all(
        &self,
        principal: &AgentId,
        slot: Slot,
        resource: &AgentId,
        basis: Basis,
    ) -> bool {
        self.decide_on(principal, resource, basis, Asked::All(slot))
    }

    /// THE ONE DECISION: `asked` of `principal` on `resource`, against its set on
    /// `basis`. A decision made before is answered from the index; a new one is
    /// evaluated over the two entities and kept. A missing or remote end answers
    /// `false` (never kept: it has no entity).
    fn decide_on(&self, principal: &AgentId, resource: &AgentId, basis: Basis, asked: Asked) -> bool {
        self.refresh_authz(principal);
        // The generation is read BEFORE the entities are built: a tree change
        // (an unregister, a replacing register) between the two bumps it, so a
        // decision over the old entities is never kept under the new generation.
        let generation = {
            let ix = self.authz.read().expect("authz index poisoned");
            if let Some(d) = ix.decided(principal, resource, basis, &asked) {
                return d;
            }
            ix.generation
        };
        let Some((es, whole)) = self.request_entities(principal, resource) else {
            return false;
        };
        let d = {
            let ix = self.authz.read().expect("authz index poisoned");
            ix.set_of(principal, basis).is_some_and(|ps| match &asked {
                Asked::Act(act) => ix.decide(ps, &es, principal, act, resource),
                Asked::All(slot) => ix.decide_all(ps, &es, principal, *slot, resource),
            })
        };
        if whole {
            let mut ix = self.authz.write().expect("authz index poisoned");
            if ix.generation == generation {
                ix.keep(principal, resource, basis, asked, d);
            }
        }
        d
    }

    /// Is `res` in `anc`'s tree (`anc` itself included)? Read off `res`'s
    /// ancestor chain; a missing or remote `res` is in no tree but its own.
    pub(crate) fn in_tree(&self, res: &AgentId, anc: &AgentId) -> bool {
        if res == anc {
            return true;
        }
        self.grant_entity(res)
            .is_some_and(|e| e.chain.iter().any(|a| a == anc))
    }

    /// [`Index::decide`] of `ps` over the request's two entities (tests: a
    /// global set against the per-principal ones).
    #[cfg(test)]
    pub(crate) fn decide_with(&self, ps: &PolicySet, principal: &AgentId, act: &Act, resource: &AgentId) -> bool {
        let Some((es, _)) = self.request_entities(principal, resource) else {
            return false;
        };
        self.authz.read().expect("authz index poisoned").decide(ps, &es, principal, act, resource)
    }
}
