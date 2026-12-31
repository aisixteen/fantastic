//! The Cedar side of the grant model (v9, #754): every local agent as a Cedar
//! entity, and each principal's `can` lines as its own Cedar policy sets.
//!
//! - The entity is `Agent in [Agent] {id, bundle, parent?}`: `id` is an attribute
//!   because `like` needs a string, `bundle` is `handler_module` as stored (`""`
//!   for a bare agent), and the parents set is the agent's whole ancestor chain.
//! - A principal's set is the GENERIC policies (position, never upward, structure)
//!   followed by the policies its lines generate. The `written` set is the same
//!   without the position permit: what its record holds, for the writer check.
//!   The `wide` set keeps only the written lines that reach a target's whole
//!   tree: a handed-out `call`/`update` line on a literal id reaches that id's
//!   whole tree, so only such a hold may justify it.
//! - A request is decided against TWO entities, its principal's and its
//!   resource's, each carrying its whole ancestor chain as parents: the tree is
//!   its own transitive closure, so nothing is computed across agents.
//!
//! Nothing here caches a decision: [`super::compiled`] asks Cedar when a tree or
//! a `can` changes and keeps the answers; the checks it does not keep ask Cedar
//! per call over the sets and entities its snapshot publishes. Tree reach in
//! those checks is Cedar's `in` ([`Cedar::within`]).

use super::line::{parse_can, Level, Line, Target, What};
use crate::agent::{Agent, AgentId};
use cedar_policy::{
    Authorizer, Context, Decision, Entities, Entity, EntityId, EntityTypeName, EntityUid, Policy,
    PolicyId, PolicySet, Request, RestrictedExpression,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;

/// The Cedar schema of the grant model. The entities are built by the kernel in
/// this shape alone ([`Cedar::entity`]), so a request is not validated
/// against it at run time; the tests check that every entity conforms.
#[cfg(test)]
pub(crate) const SCHEMA: &str = r#"
entity Agent in [Agent] { id: String, bundle: String, parent?: Agent };
action call appliesTo { principal: Agent, resource: Agent, context: { verb: String } };
action update appliesTo { principal: Agent, resource: Agent, context: { field: String } };
action create appliesTo { principal: Agent, resource: Agent, context: { bundle: String, new_id: String } };
action delete appliesTo { principal: Agent, resource: Agent };
"#;

/// Position: every agent calls every verb on its own tree and creates under it, and
/// updates and deletes the agents below it ([`FORBIDS`] keeps its own record and its
/// ancestors' out, and the structure fields).
const POSITION: &str =
    "permit(principal, action in [Action::\"call\", Action::\"create\", Action::\"update\", Action::\"delete\"], resource) when { resource in principal };\n";

/// The structure of a record: set once, by `create_agent`, never updated
/// ([`FORBIDS`] names the same three).
pub(crate) const STRUCTURE: [&str; 3] = ["id", "parent", "handler_module"];

/// Never upward (nothing changes or deletes its own record or an ancestor's), and
/// structure ([`STRUCTURE`] are not fields).
const FORBIDS: &str = "forbid(principal, action in [Action::\"update\", Action::\"delete\"], resource) when { principal in resource };\n\
forbid(principal, action == Action::\"update\", resource) when { [\"id\",\"parent\",\"handler_module\"].contains(context.field) };\n";

/// Tree reach: the resource is in the principal's tree (itself included).
/// Cedar's `in` over the resource's entity, whose parents are its whole chain.
const TREE: &str = "permit(principal, action, resource) when { resource in principal };\n";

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

/// The slot of a line that may hold a `*`: [`Cedar::decide_all`] answers whether every
/// value of it is allowed (a `*` slot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// The verb of a `call`.
    Verb,
    /// The field of an `update`.
    Field,
}

/// The Cedar evaluator: the authorizer, the base set and the uids it asks with.
/// Holds no decision.
pub(crate) struct Cedar {
    /// GENERIC only: the set of a principal with no lines.
    pub(crate) base: PolicySet,
    /// [`TREE`] alone: the tree reach check.
    tree: PolicySet,
    /// The Cedar authorizer.
    authorizer: Authorizer,
    /// `Agent`.
    agent_type: EntityTypeName,
    /// `Action::"call"`, `"update"`, `"create"`, `"delete"`.
    actions: [EntityUid; 4],
}

/// One principal's policy sets, built from its `can`.
pub(crate) struct Sets {
    /// The `can` they were built from.
    pub(crate) can: Value,
    /// Its lines.
    pub(crate) lines: Vec<Line>,
    /// GENERIC + its lines ([`Basis::Whole`]).
    pub(crate) whole: PolicySet,
    /// Its lines without the position permit ([`Basis::Written`]).
    pub(crate) written: PolicySet,
    /// Its written lines that reach a whole tree ([`Basis::Wide`]).
    pub(crate) wide: PolicySet,
    /// Its `create` lines' `who` and tree alone, one permit per line whose
    /// policy id is the line's index in [`Self::lines`]; `None` without a
    /// `create` line. Which lines cover a new id under a node
    /// ([`Cedar::who_lines`]).
    pub(crate) who: Option<PolicySet>,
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

/// The `who` set of `principal`'s lines ([`Sets::who`]): per `create` line on
/// `t`, `create` anywhere in `t`'s tree when `context.new_id` is `like` one of
/// its `who` ids (any id for `*`), with the line's index as its policy id.
fn who_set(principal: &str, lines: &[Line]) -> Option<PolicySet> {
    let mut ps = PolicySet::new();
    for (i, l) in lines.iter().enumerate() {
        let (Target::Id(t), Level::Create { who, .. }) = (&l.target, &l.level) else {
            continue;
        };
        let text = permit(
            principal,
            "create",
            &format!("resource in Agent::{}", q(t)),
            vec![who_cond("context.new_id", who)],
        );
        let added = Policy::parse(Some(PolicyId::new(i.to_string())), &text)
            .map_err(|e| e.to_string())
            .and_then(|p| ps.add(p).map_err(|e| e.to_string()));
        if let Err(e) = added {
            crate::elog!("  [kernel] grant policies do not parse: {e}");
        }
    }
    let any = ps.policies().next().is_some();
    any.then_some(ps)
}

/// A policy set from generated text; a text that does not parse is a programming
/// error, logged, and holds nothing.
fn parse_set(text: &str) -> PolicySet {
    text.parse().unwrap_or_else(|e| {
        crate::elog!("  [kernel] grant policies do not parse: {e}");
        PolicySet::new()
    })
}

/// `f`, an evaluation by Cedar, on a stack it can measure. Cedar refuses to evaluate with
/// less than 100 KiB left ("recursion limit reached"), and on musl the main thread reports
/// only the part of its stack in use so far as its whole stack: in a static Linux build every
/// check made there failed. With less than [`STACK_LEFT`] reported, `f` runs on a new stack.
fn evaluate<T>(f: impl FnOnce() -> T) -> T {
    stacker::maybe_grow(STACK_LEFT, STACK_NEW, f)
}

const STACK_LEFT: usize = 256 * 1024;
const STACK_NEW: usize = 2 * 1024 * 1024;

/// The string `v` as a Cedar value.
fn s(v: &str) -> RestrictedExpression {
    RestrictedExpression::new_string(v.to_string())
}

impl Cedar {
    /// The evaluator: the base set parsed once.
    pub(crate) fn new() -> Self {
        let action = |n: &str| -> EntityUid {
            EntityUid::from_type_name_and_id(
                EntityTypeName::from_str("Action").expect("Action is a type name"),
                EntityId::new(n),
            )
        };
        Cedar {
            base: parse_set(&generic()),
            tree: parse_set(TREE),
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
    pub(crate) fn entity(&self, a: &Agent, chain: &[AgentId]) -> Option<Entity> {
        evaluate(|| {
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
            let parents: HashSet<EntityUid> =
                chain.iter().map(|id| self.uid(id.as_str())).collect();
            Entity::new(self.uid(a.id.as_str()), attrs, parents)
                .map_err(|e| {
                    crate::elog!("  [kernel] agent {} is no grant entity: {e}", a.id.as_str())
                })
                .ok()
        })
    }

    /// `principal`'s sets, built from `can`; `None` when it holds no line (its
    /// whole set is then [`Self::base`], and its written and wide sets allow
    /// nothing).
    pub(crate) fn sets(&self, principal: &AgentId, can: Value) -> Option<Sets> {
        let lines = lines_of(&can);
        if lines.is_empty() {
            return None;
        }
        let text = line_policies(principal.as_str(), &lines);
        let whole = parse_set(&format!("{}{text}", generic()));
        let written = parse_set(&format!("{FORBIDS}{text}"));
        let wide = parse_set(&format!(
            "{FORBIDS}{}",
            wide_policies(principal.as_str(), &lines)
        ));
        let who = who_set(principal.as_str(), &lines);
        Some(Sets {
            can,
            lines,
            whole,
            written,
            wide,
            who,
        })
    }

    /// The set a principal with `sets` is checked against on `basis`: for
    /// [`Basis::Whole`] its own, or the base when it has none; `None` (nothing
    /// allowed) for a written or wide basis without lines.
    pub(crate) fn set_of<'a>(
        &'a self,
        sets: Option<&'a Sets>,
        basis: Basis,
    ) -> Option<&'a PolicySet> {
        match (basis, sets) {
            (Basis::Whole, None) => Some(&self.base),
            (Basis::Whole, Some(s)) => Some(&s.whole),
            (Basis::Written, s) => s.map(|s| &s.written),
            (Basis::Wide, s) => s.map(|s| &s.wide),
        }
    }

    /// Does `ps` allow `principal` to do `act` on `resource`, over `es` (the two
    /// ends' entities)?
    pub(crate) fn decide(
        &self,
        ps: &PolicySet,
        es: &Entities,
        principal: &AgentId,
        act: &Act,
        resource: &AgentId,
    ) -> bool {
        evaluate(|| {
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
            self.authorizer.is_authorized(&req, ps, es).decision() == Decision::Allow
        })
    }

    /// The indices of the `create` lines in `sets` whose target's tree holds
    /// `resource` and whose `who` matches `new_id`: the permits of its `who`
    /// set that decide the request ([`Sets::who`]). `es` holds the resource's
    /// entity, or nothing for a resource with no node (then only a line on the
    /// resource itself covers it).
    pub(crate) fn who_lines(
        &self,
        sets: &Sets,
        es: &Entities,
        principal: &AgentId,
        resource: &AgentId,
        new_id: &str,
    ) -> Vec<usize> {
        evaluate(|| {
            let Some(ps) = &sets.who else {
                return Vec::new();
            };
            let Ok(ctx) = Context::from_pairs([("new_id".to_string(), s(new_id))]) else {
                return Vec::new();
            };
            let Ok(req) = Request::new(
                self.uid(principal.as_str()),
                self.actions[2].clone(),
                self.uid(resource.as_str()),
                ctx,
                None,
            ) else {
                return Vec::new();
            };
            let r = self.authorizer.is_authorized(&req, ps, es);
            let mut out: Vec<usize> = r
                .diagnostics()
                .reason()
                .filter_map(|id| AsRef::<str>::as_ref(id).parse().ok())
                .collect();
            out.sort_unstable();
            out
        })
    }

    /// Is `resource` in `anc`'s tree (`anc` itself included)? `es` holds the
    /// resource's entity; `anc` needs none (a remote or missing ancestor is
    /// still named in the resource's parents).
    pub(crate) fn within(&self, es: &Entities, resource: &AgentId, anc: &AgentId) -> bool {
        evaluate(|| {
            let Ok(req) = Request::new(
                self.uid(anc.as_str()),
                self.actions[3].clone(),
                self.uid(resource.as_str()),
                Context::empty(),
                None,
            ) else {
                return false;
            };
            self.authorizer
                .is_authorized(&req, &self.tree, es)
                .decision()
                == Decision::Allow
        })
    }

    /// Does `ps` allow `principal` every value of `slot` on `resource`? For the verb
    /// (`call`) a partial evaluation with it unknown. For the field (`update`) the field `*`:
    /// a permit that lists fields never lists it ([`in_list`]), and the structure fields
    /// ([`STRUCTURE`]), which nobody updates, do not count against every field.
    pub(crate) fn decide_all(
        &self,
        ps: &PolicySet,
        es: &Entities,
        principal: &AgentId,
        slot: Slot,
        resource: &AgentId,
    ) -> bool {
        evaluate(|| {
            if slot == Slot::Field {
                return self.decide(ps, es, principal, &Act::Update("*".to_string()), resource);
            }
            let verb = RestrictedExpression::new_unknown("verb");
            let Ok(ctx) = Context::from_pairs([("verb".to_string(), verb)]) else {
                return false;
            };
            let Ok(req) = Request::new(
                self.uid(principal.as_str()),
                self.actions[0].clone(),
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
        })
    }
}
