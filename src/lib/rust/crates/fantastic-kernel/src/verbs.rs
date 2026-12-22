//! VERBS DECLARED ONCE — the one place a verb's arguments are stated (issue #642).
//!
//! A bundle declares each verb as a struct (`#[derive(Deserialize, JsonSchema)]`,
//! `#[serde(deny_unknown_fields)]`): its fields are the arguments, `Option` or
//! `#[serde(default)]` for optional ones, `///` for descriptions; the struct's own
//! `///` says what the verb does. [`verbs!`] lists them (`VERBS` + `enum Call`),
//! [`record!`] declares the fields `create_agent` / `update_agent` may set.
//!
//! THE AGENT, NOT THE KERNEL, CHECKS THE CALL, AND THE GENERATED CODE OWNS THE
//! DISPATCH. A bundle implements [`Handler`](crate::bundle::Handler): its `handle`
//! takes the typed `Call` and nothing else, so no bundle can see a raw payload. The
//! `Call` the `verbs!` macro generates implements [`Parse`], the shared library
//! entry the kernel-facing [`Bundle`](crate::Bundle) runs BEFORE the handler: the
//! verb is in the list (builtin, from `verbs!`, or dynamic, from
//! [`Handler::dynamic_verbs`](crate::bundle::Handler::dynamic_verbs)), then each argument
//! is read as its declared type when it came as text, then known, present when required
//! and of its type — ONE engine, the JSON schema ([`validate`]): every fault is told by
//! its path and the refusal is the agent's reply. A record field is known to the bundle's own record
//! declaration ([`check_record`]). `reflect` renders the same
//! declarations ([`line`], [`detail`]).

use serde_json::{json, Map, Value};
use std::sync::OnceLock;

use crate::refusal::{refusal_hint, with, BAD_ARG, MISSING_ARG, RESERVED_ID, UNHANDLED};
use crate::texts::Texts;
use crate::typing;

#[doc(hidden)]
pub use schemars;
#[doc(hidden)]
pub use serde;
#[doc(hidden)]
pub use serde_json;

/// One declared verb: its name and its arguments' struct, kept as the JSON schema.
/// The schema's descriptions come from the declaring crate's resource file
/// ([`described`]), keyed `verb.<name>` and `verb.<name>.<path>`; a doc comment on
/// the struct reaches no schema.
pub struct Verb {
    /// The verb's name — `payload["type"]`.
    pub name: &'static str,
    make: fn() -> Value,
    texts: &'static Texts,
    schema: OnceLock<Value>,
}

impl Verb {
    /// Declare `name` as the struct `T`, its descriptions in `texts`. What
    /// [`verbs!`] calls.
    pub const fn of<T: schemars::JsonSchema>(name: &'static str, texts: &'static Texts) -> Verb {
        Verb {
            name,
            make: schema_of::<T>,
            texts,
            schema: OnceLock::new(),
        }
    }

    /// The JSON schema of the verb's arguments (subschemas inlined), its
    /// descriptions from the resource file, built once.
    ///
    /// # Panics
    /// When the resource file has a `verb.<name>` key the schema has no place for.
    pub fn schema(&self) -> &Value {
        self.schema
            .get_or_init(|| described((self.make)(), self.texts, &format!("verb.{}", self.name)))
    }

    /// What the verb does — the struct's doc comment.
    pub fn doc(&self) -> String {
        doc_of(self.schema())
    }
}

/// The fields a bundle's agents' RECORD may carry, declared as a struct like a
/// verb's arguments. What [`record!`] builds. Its descriptions come from the
/// declaring crate's resource file, keyed `record.<name>` and `record.<name>.<path>`
/// where `<name>` is the struct's name.
pub struct RecordDecl {
    make: fn() -> Value,
    texts: &'static Texts,
    name: &'static str,
    schema: OnceLock<Value>,
    /// `true` when the record is freeform: any field is accepted (a bundle
    /// marks it explicitly — a script agent carries the fields its program reads).
    pub open: bool,
}

impl RecordDecl {
    /// Declare the record as the struct `T` named `name`, its descriptions in
    /// `texts`.
    pub const fn of<T: schemars::JsonSchema>(
        open: bool,
        texts: &'static Texts,
        name: &'static str,
    ) -> Self {
        RecordDecl {
            make: schema_of::<T>,
            texts,
            name,
            schema: OnceLock::new(),
            open,
        }
    }

    /// The JSON schema of the record struct, its descriptions from the resource
    /// file, built once.
    ///
    /// # Panics
    /// When the resource file has a `record.<name>` key the schema has no place for.
    pub fn schema(&self) -> &Value {
        self.schema
            .get_or_init(|| described((self.make)(), self.texts, &format!("record.{}", self.name)))
    }

    /// One field of a record as an agent reads it: the record's own value when it is
    /// of the type the declaration states for the field, else the `default` the
    /// declaration states. The default lives ONLY in the declaration; a reader names no
    /// constant of its own.
    #[must_use]
    pub fn get(&self, meta: &Map<String, Value>, field: &str) -> Option<Value> {
        let decl = self.schema().get("properties").and_then(|p| p.get(field));
        meta.get(field)
            .filter(|v| decl.map_or(!v.is_null(), |d| fits(d, self.schema(), v)))
            .cloned()
            .or_else(|| {
                decl.and_then(|f| f.get("default"))
                    .filter(|d| !d.is_null())
                    .cloned()
            })
    }
}

/// The kernel's validator texts (#760): the argument lists `reflect` shows and the
/// refusals the schema check gives, as templates by key.
static VALIDATOR_TEXTS: Texts = Texts::new(include_str!("res/validator.txt"));

/// The validator text `key` with its `{name}` parameters filled from `params`.
///
/// # Panics
/// When `res/validator.txt` has no `key` or the template names a parameter
/// `params` lacks.
pub(crate) fn say(key: &str, params: &[(&str, &str)]) -> String {
    VALIDATOR_TEXTS.render(key, params)
}

/// `names` as `a or b or c`.
pub(crate) fn either(names: &[&str]) -> String {
    let mut it = names.iter();
    let first = it.next().map_or_else(String::new, |n| (*n).to_string());
    it.fold(first, |a, b| say("either", &[("a", &a), ("b", b)]))
}

fn schema_of<T: schemars::JsonSchema>() -> Value {
    let settings = schemars::gen::SchemaSettings::draft07().with(|s| {
        s.inline_subschemas = true;
    });
    let root = settings.into_generator().into_root_schema_for::<T>();
    serde_json::to_value(root).unwrap_or(Value::Null)
}

/// `schema` with its descriptions taken from `texts`: the node at key `k` carries
/// the text of `k`, and no other description (a doc comment's is dropped). The root's
/// key is `prefix`; a property adds `.<name>`, the item schema of a list `.[]`, the
/// value schema of a map `.{}`, an alternative of `anyOf`, `oneOf` or `allOf`
/// `.<keyword><index>`, a definition `.#<name>`. A description stands where schemars
/// writes one.
///
/// # Panics
/// When `texts` has a key `prefix` or `prefix.…` that names no node of the schema.
fn described(mut schema: Value, texts: &Texts, prefix: &str) -> Value {
    let mut used: Vec<String> = Vec::new();
    describe(&mut schema, prefix.to_string(), texts, &mut used);
    let below = format!("{prefix}.");
    let stray: Vec<&str> = texts
        .keys()
        .filter(|k| (*k == prefix || k.starts_with(&below)) && !used.iter().any(|u| u == k))
        .collect();
    assert!(
        stray.is_empty(),
        "resource keys that name no schema node: {stray:?}"
    );
    schema
}

fn describe(node: &mut Value, key: String, texts: &Texts, used: &mut Vec<String>) {
    let Value::Object(o) = node else {
        return;
    };
    match texts.get(&key) {
        Some(text) => {
            used.push(key.clone());
            let text = Value::String(text.to_string());
            match o.get_mut("description") {
                Some(slot) => *slot = text,
                None => {
                    // Where schemars writes a description: after `$schema`, `$id` and `title`.
                    let at = o
                        .keys()
                        .take_while(|k| matches!(k.as_str(), "$schema" | "$id" | "title"))
                        .count();
                    o.shift_insert(at, "description".to_string(), text);
                }
            }
        }
        None => {
            o.shift_remove("description");
        }
    }
    for (k, v) in o.iter_mut() {
        match (k.as_str(), v) {
            ("properties" | "definitions", Value::Object(m)) => {
                let mark = if k == "definitions" { "#" } else { "" };
                for (name, child) in m.iter_mut() {
                    describe(child, format!("{key}.{mark}{name}"), texts, used);
                }
            }
            ("items", child @ Value::Object(_)) => {
                describe(child, format!("{key}.[]"), texts, used)
            }
            ("additionalProperties", child @ Value::Object(_)) => {
                describe(child, format!("{key}.{{}}"), texts, used);
            }
            ("anyOf" | "oneOf" | "allOf", Value::Array(alts)) => {
                for (i, child) in alts.iter_mut().enumerate() {
                    describe(child, format!("{key}.{k}{i}"), texts, used);
                }
            }
            _ => {}
        }
    }
}

/// The keys of each resource file behind `verbs` and `records` that name no node of
/// their schemas: a text no model ever sees. A resource file is judged against the
/// declarations given here only, so a caller passes every verb and record that uses it.
#[must_use]
pub fn unused_texts<'a>(
    verbs: impl IntoIterator<Item = &'a Verb>,
    records: impl IntoIterator<Item = &'a RecordDecl>,
) -> Vec<String> {
    let mut by_file: Vec<(&'static Texts, Vec<String>)> = Vec::new();
    let mut walk = |texts: &'static Texts, make: fn() -> Value, key: String| {
        let at = match by_file.iter().position(|(t, _)| std::ptr::eq(*t, texts)) {
            Some(at) => at,
            None => {
                by_file.push((texts, Vec::new()));
                by_file.len() - 1
            }
        };
        describe(&mut make(), key, texts, &mut by_file[at].1);
    };
    for v in verbs {
        walk(v.texts, v.make, format!("verb.{}", v.name));
    }
    for r in records {
        walk(r.texts, r.make, format!("record.{}", r.name));
    }
    let mut unused = Vec::new();
    for (texts, used) in &by_file {
        unused.extend(
            texts
                .keys()
                .filter(|k| !used.iter().any(|u| u == k))
                .map(str::to_string),
        );
    }
    unused
}

/// A verb that exists per AGENT INSTANCE, produced at runtime (an MCP client's
/// tools): the same schema shape as a builtin verb's, checked by the same engine.
#[derive(Debug, Clone, PartialEq)]
pub struct DynVerb {
    /// The verb's name — `payload["type"]`.
    pub name: String,
    /// The JSON schema of its arguments (`type: object`, `properties`, `required`);
    /// its `description` is what the verb does.
    pub schema: Value,
}

impl DynVerb {
    /// Declare a dynamic verb from a name, what it does and the JSON schema of its
    /// arguments (an MCP tool's `name`, `description`, `inputSchema`).
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: &str,
        input_schema: &Map<String, Value>,
    ) -> DynVerb {
        let mut schema = input_schema.clone();
        schema.insert("type".to_string(), json!("object"));
        schema.insert("description".to_string(), json!(description));
        DynVerb {
            name: name.into(),
            schema: Value::Object(schema),
        }
    }
}

/// A JSON SCHEMA given as an argument, for its declaration
/// (`#[schemars(with = "Option<fantastic_kernel::verbs::SchemaWords>")]`): the words the
/// entry reads, each of its type; any other word is free.
#[derive(schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct SchemaWords {
    #[serde(rename = "type")]
    kind: Option<OneOrMore>,
    description: Option<String>,
    properties: Option<std::collections::BTreeMap<String, SchemaWords>>,
    required: Option<Vec<String>>,
    items: Option<Box<SchemaWords>>,
    additional_properties: Option<Rest>,
    any_of: Option<Vec<SchemaWords>>,
    one_of: Option<Vec<SchemaWords>>,
    all_of: Option<Vec<SchemaWords>>,
    definitions: Option<std::collections::BTreeMap<String, SchemaWords>>,
    #[serde(rename = "$defs")]
    defs: Option<std::collections::BTreeMap<String, SchemaWords>>,
    #[serde(rename = "$ref")]
    reference: Option<String>,
    pattern: Option<String>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    exclusive_minimum: Option<f64>,
    exclusive_maximum: Option<f64>,
    min_length: Option<u64>,
    max_length: Option<u64>,
    min_items: Option<u64>,
    max_items: Option<u64>,
    write_only: Option<bool>,
}

/// A type, or several.
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum OneOrMore {
    One(String),
    More(Vec<String>),
}

/// Whether other fields are taken, or what they are.
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum Rest {
    Any(bool),
    Of(Box<SchemaWords>),
}

/// One verb a running program declares: its name, what it does and the JSON schema of
/// its arguments.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "inputSchema")]
    input_schema: Map<String, Value>,
}

/// The verbs a RUNNING PROGRAM declares for its agent at runtime (an exec_bridge
/// agent's child process): shared library state a bundle keeps, one list per agent.
/// The program sends `[{name, description, inputSchema}]`; [`declare`](Self::declare)
/// checks it and REPLACES the agent's list; the bundle's `dynamic_verbs` returns
/// [`of`](Self::of), so the entry validates later calls (mail) of those verbs with
/// the same engine as every other verb. No "accept any verb" mode.
#[derive(Debug, Default)]
pub struct DynRegistry {
    by_agent: std::sync::Mutex<std::collections::HashMap<String, Vec<DynVerb>>>,
}

impl DynRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace `agent`'s declared verbs with the program's `declaration` — a JSON
    /// list of `{name, description?, inputSchema?}`. `reserved` are the verbs the
    /// bundle already answers (`&[VERBS, declared::common::VERBS]`): a program cannot
    /// redeclare one, nor declare a name twice. `Err` is the refusal naming the entry.
    pub fn declare(
        &self,
        agent: &str,
        declaration: &Value,
        reserved: &[&[Verb]],
    ) -> Result<(), Value> {
        let bad = |why: String| {
            refusal_hint(
                BAD_ARG,
                crate::refusal::text("declare.bad", &[("why", &why)]),
                crate::refusal::text("declare.bad.hint", &[]),
            )
        };
        let items: Vec<Declaration> =
            serde_json::from_value(declaration.clone()).map_err(|e| bad(e.to_string()))?;
        let mut out: Vec<DynVerb> = Vec::new();
        for item in items {
            if item.name.is_empty()
                || reserved
                    .iter()
                    .any(|l| l.iter().any(|v| v.name == item.name))
                || out.iter().any(|d| d.name == item.name)
            {
                return Err(bad(crate::refusal::text(
                    "declare.taken",
                    &[("name", &fantastic_bundle::quote_str(&item.name))],
                )));
            }
            out.push(DynVerb::new(
                item.name,
                &item.description,
                &item.input_schema,
            ));
        }
        self.lock().insert(agent.to_string(), out);
        Ok(())
    }

    /// `agent`'s declared verbs now (empty before the program declared any).
    #[must_use]
    pub fn of(&self, agent: &str) -> Vec<DynVerb> {
        self.lock().get(agent).cloned().unwrap_or_default()
    }

    /// Drop `agent`'s verbs (its program ended).
    pub fn forget(&self, agent: &str) {
        self.lock().remove(agent);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, Vec<DynVerb>>> {
        self.by_agent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A call of a dynamic verb, its arguments checked against the declared schema.
#[derive(Debug)]
pub struct DynCall {
    /// The verb's name.
    pub name: String,
    /// Its arguments (the payload without `type`).
    pub args: Value,
}

/// What a call resolved to.
#[doc(hidden)]
#[derive(Debug)]
pub enum Resolved<'a> {
    /// A builtin verb of the bundle (or a common one): its name, arguments checked.
    Builtin(&'static str, Args<'a>),
    /// A dynamic verb of the agent.
    Dynamic(DynCall),
}

/// THE ENTRY of every call to a bundle's agents, implemented by the `Call` that
/// [`verbs!`] generates: the verb is looked up (builtin, common, dynamic), its
/// arguments are checked against the declaration and typed. `Err` is the agent's
/// reply. The kernel-facing [`Bundle`](crate::Bundle) runs it before the handler, so
/// a handler only ever sees a `Call`.
pub trait Parse: Sized + Send + 'static {
    /// Parse `payload` as a call to the agent `agent`, whose verbs built at runtime
    /// are `dynamic`.
    fn parse(agent: &str, payload: &Value, dynamic: &[DynVerb]) -> Result<Self, Value>;

    /// [`Self::parse`] of a SHARED payload: the same checks and the same answers;
    /// when nothing else holds the payload its arguments are taken out of it
    /// (moved, not copied) into the typed call.
    fn parse_shared(
        agent: &str,
        payload: std::sync::Arc<Value>,
        dynamic: &[DynVerb],
    ) -> Result<Self, Value> {
        Self::parse(agent, &payload, dynamic)
    }
}

/// Declare a bundle's verbs: `verbs! { "name" => Struct, … }` generates
/// `pub static VERBS`, `pub enum Call` with one variant per struct (named like it)
/// and its ENTRY, `impl Parse for Call`: the shared parse + validation that replies
/// with the refusal when the call is not one of the verbs.
///
/// `verbs! { dynamic; "name" => Struct, … }` is the form for a bundle whose agents
/// also carry verbs built at runtime: `Call` has a `Dynamic(DynCall)` variant and
/// the bundle implements `Handler::dynamic_verbs`.
#[macro_export]
macro_rules! verbs {
    // The kernel's own lists (`declared`): no `Reflect` variant added, nothing
    // dynamic; `Call::parse(agent, payload)` answers `Result<Call, refusal>`.
    (@own texts: $texts:path; $($name:literal => $ty:ident),+ $(,)?) => {
        $crate::verbs!(
            @list args $texts
            [&[VERBS]]
            [] []
            $($name => $ty),+
        );
        impl Call {
            /// THE ENTRY of every call to the kernel's own verbs (it is an agent
            /// too): resolve the verb (unknown ⇒ the refusal listing what it
            /// answers), check its arguments against the declaration, then type
            /// them. `Err` is the kernel's reply.
            pub fn parse(
                agent: &str,
                payload: &$crate::verbs::serde_json::Value,
            ) -> Result<Call, $crate::verbs::serde_json::Value> {
                let (vname, args) = $crate::verbs::resolve_builtin(agent, payload, &[VERBS])?;
                Self::arm(agent, payload, vname, args)
            }
        }
    };
    // A bundle's list with verbs built at runtime.
    (texts: $texts:path; dynamic; $($name:literal => $ty:ident),+ $(,)?) => {
        $crate::verbs!(
            @list args $texts
            [&[VERBS, $crate::declared::common::VERBS]]
            [
                /// The `reflect` verb every agent answers.
                Reflect($crate::declared::common::Reflect),
                /// A verb built at runtime for this agent.
                Dynamic($crate::verbs::DynCall),
            ]
            [
                "reflect" => Self::typed::<$crate::declared::common::Reflect>("reflect", args).map(Call::Reflect),
            ]
            $($name => $ty),+
        );
        impl $crate::verbs::Parse for Call {
            fn parse(
                agent: &str,
                payload: &$crate::verbs::serde_json::Value,
                dynamic: &[$crate::verbs::DynVerb],
            ) -> Result<Call, $crate::verbs::serde_json::Value> {
                match $crate::verbs::resolve(
                    agent,
                    payload,
                    &[VERBS, $crate::declared::common::VERBS],
                    dynamic,
                )? {
                    $crate::verbs::Resolved::Dynamic(call) => {
                        Ok(Call::Dynamic(call))
                    }
                    $crate::verbs::Resolved::Builtin(vname, args) => {
                        Self::arm(agent, payload, vname, args)
                    }
                }
            }
            fn parse_shared(
                agent: &str,
                payload: ::std::sync::Arc<$crate::verbs::serde_json::Value>,
                dynamic: &[$crate::verbs::DynVerb],
            ) -> Result<Call, $crate::verbs::serde_json::Value> {
                let lists = &[VERBS, $crate::declared::common::VERBS];
                match ::std::sync::Arc::try_unwrap(payload) {
                    Err(shared) => <Self as $crate::verbs::Parse>::parse(agent, &shared, dynamic),
                    Ok(owned) => match $crate::verbs::resolve_taken(agent, owned, lists, dynamic)? {
                        $crate::verbs::Resolved::Dynamic(call) => Ok(Call::Dynamic(call)),
                        $crate::verbs::Resolved::Builtin(vname, args) => {
                            Self::arm(agent, &$crate::verbs::serde_json::Value::Null, vname, args)
                        }
                    },
                }
            }
        }
    };
    // A bundle with no verb of its own: it answers the `reflect` every agent answers.
    () => {
        /// Every verb this bundle declares: none of its own.
        pub static VERBS: &[$crate::verbs::Verb] = &[];

        /// A call of this bundle's agents: `reflect` alone.
        #[derive(Debug)]
        pub enum Call {
            /// The `reflect` verb every agent answers.
            Reflect($crate::declared::common::Reflect),
        }

        impl $crate::verbs::Parse for Call {
            fn parse(
                agent: &str,
                payload: &$crate::verbs::serde_json::Value,
                _dynamic: &[$crate::verbs::DynVerb],
            ) -> Result<Call, $crate::verbs::serde_json::Value> {
                let (_, args) = $crate::verbs::resolve_builtin(
                    agent,
                    payload,
                    &[VERBS, $crate::declared::common::VERBS],
                )?;
                args.decode::<$crate::declared::common::Reflect>("reflect")
                    .map(Call::Reflect)
            }
        }

    };
    (texts: $texts:path; $($name:literal => $ty:ident),+ $(,)?) => {
        $crate::verbs!(
            @list args $texts
            [&[VERBS, $crate::declared::common::VERBS]]
            [
                /// The `reflect` verb every agent answers.
                Reflect($crate::declared::common::Reflect),
            ]
            [
                "reflect" => Self::typed::<$crate::declared::common::Reflect>("reflect", args).map(Call::Reflect),
            ]
            $($name => $ty),+
        );
        impl $crate::verbs::Parse for Call {
            fn parse(
                agent: &str,
                payload: &$crate::verbs::serde_json::Value,
                _dynamic: &[$crate::verbs::DynVerb],
            ) -> Result<Call, $crate::verbs::serde_json::Value> {
                let (vname, args) = $crate::verbs::resolve_builtin(
                    agent,
                    payload,
                    &[VERBS, $crate::declared::common::VERBS],
                )?;
                Self::arm(agent, payload, vname, args)
            }
            fn parse_shared(
                agent: &str,
                payload: ::std::sync::Arc<$crate::verbs::serde_json::Value>,
                dynamic: &[$crate::verbs::DynVerb],
            ) -> Result<Call, $crate::verbs::serde_json::Value> {
                let lists = &[VERBS, $crate::declared::common::VERBS];
                match ::std::sync::Arc::try_unwrap(payload) {
                    Err(shared) => <Self as $crate::verbs::Parse>::parse(agent, &shared, dynamic),
                    Ok(owned) => {
                        let (vname, args) = $crate::verbs::resolve_builtin_taken(agent, owned, lists)?;
                        Self::arm(agent, &$crate::verbs::serde_json::Value::Null, vname, args)
                    }
                }
            }
        }
    };
    (@list $args:ident $texts:path
        [$lists:expr]
        [$($variant:tt)*] [$($arm:tt)*]
        $($name:literal => $ty:ident),+) => {
        /// Every verb this bundle declares: the list its entry validates a call
        /// against and `reflect` renders.
        pub static VERBS: &[$crate::verbs::Verb] = &__DECLARED_VERBS;

        #[doc(hidden)]
        static __DECLARED_VERBS: [$crate::verbs::Verb; [$($name),+].len()] = [
            $( $crate::verbs::Verb::of::<$ty>($name, &$texts) ),+
        ];

        // Each schema takes its descriptions from the resource file without a key
        // left over under its own name ([`Verb::schema`] panics on one).
        #[cfg(test)]
        #[test]
        fn verb_schemas_take_their_texts() {
            for verb in VERBS {
                let _ = verb.schema();
            }
        }

        /// A call of one of this bundle's verbs, its arguments typed.
        #[derive(Debug)]
        #[allow(dead_code, clippy::large_enum_variant)]
        pub enum Call {
            $($variant)*
            $(
                #[doc = concat!("The `", $name, "` verb.")]
                $ty($ty)
            ),+
        }

        impl Call {
            fn typed<T: $crate::verbs::serde::de::DeserializeOwned>(
                verb: &str,
                args: $crate::verbs::Args<'_>,
            ) -> Result<T, $crate::verbs::serde_json::Value> {
                args.decode(verb)
            }

            // The call of a resolved builtin verb, typed.
            fn arm(
                agent: &str,
                payload: &$crate::verbs::serde_json::Value,
                vname: &str,
                $args: $crate::verbs::Args<'_>,
            ) -> Result<Call, $crate::verbs::serde_json::Value> {
                match vname {
                    $($arm)*
                    $(
                        $name => Self::typed::<$ty>($name, $args).map(Call::$ty),
                    )+
                    _ => Err($crate::verbs::unknown_verb(
                        agent,
                        payload.get("type").unwrap_or(&$crate::verbs::serde_json::Value::Null),
                        &$crate::verbs::names($lists, &[]),
                    )),
                }
            }
        }
    };
}

/// Declare a bundle's record: `record!(Struct)` generates `pub static RECORD`
/// (the fields `create_agent` / `update_agent` may set on its agents);
/// `record!(Struct, open)` marks it freeform — any field is accepted.
#[macro_export]
macro_rules! record {
    (texts: $texts:path; $ty:ident) => {
        /// The fields an agent of this bundle's record may carry.
        pub static RECORD: $crate::verbs::RecordDecl =
            $crate::verbs::RecordDecl::of::<$ty>(false, &$texts, stringify!($ty));

        // The record's schema takes its descriptions from the resource file without
        // a key left over under its own name ([`RecordDecl::schema`] panics on one).
        #[cfg(test)]
        #[test]
        fn record_schema_takes_its_texts() {
            let _ = RECORD.schema();
        }
    };
    (texts: $texts:path; $ty:ident, open) => {
        /// The fields an agent of this bundle's record may carry (freeform).
        pub static RECORD: $crate::verbs::RecordDecl =
            $crate::verbs::RecordDecl::of::<$ty>(true, &$texts, stringify!($ty));

        // The record's schema takes its descriptions from the resource file without
        // a key left over under its own name ([`RecordDecl::schema`] panics on one).
        #[cfg(test)]
        #[test]
        fn record_schema_takes_its_texts() {
            let _ = RECORD.schema();
        }
    };
}

/// The ONE builder of an outgoing call: the verb named first, then its arguments. The
/// arguments never carry a `type` (a spec key cannot override the verb): one that does
/// is a programming error.
///
/// # Panics
/// When `args` is not an object or names a `type` of its own.
#[must_use]
pub fn call(verb: &str, args: Value) -> Value {
    let Value::Object(args) = args else {
        panic!("call {verb}: the arguments are an object");
    };
    assert!(
        !args.contains_key("type"),
        "call {verb}: an argument named `type` would override the verb"
    );
    let mut out = Map::new();
    out.insert("type".to_string(), Value::String(verb.to_string()));
    out.extend(args);
    Value::Object(out)
}

/// The payload without its `type`: the arguments alone.
#[doc(hidden)]
#[must_use]
pub fn args_of(payload: &Value) -> Value {
    let mut obj = payload.as_object().cloned().unwrap_or_default();
    obj.shift_remove("type");
    Value::Object(obj)
}

// ─── reading a schema ───────────────────────────────────────────────────────

/// One argument (or record field) as a declaration states it.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    /// Field name.
    pub name: String,
    /// Its type, rendered (`string`, `int`, `list[string]`, `'a'|'b'`, `any`).
    pub ty: String,
    /// Must the call carry it?
    pub required: bool,
    /// Its default, when the declaration gives one.
    pub default: Option<Value>,
    /// Its `///` description.
    pub doc: String,
}

fn doc_of(schema: &Value) -> String {
    schema
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

/// What a value of the schema `s`, a part of `root`, is: its type and its limits.
fn label_in(s: &Value, root: &Value) -> String {
    let s = &*typing::whole(s, root);
    let mut label = base_label(s, root);
    if let Some(n) = s.get("exclusiveMinimum").and_then(Value::as_f64) {
        label.push(' ');
        label.push_str(&say("label.exclusive_minimum", &[("n", &n.to_string())]));
    }
    // an unsigned integer's own floor, 0, says nothing a reader needs
    if let Some(n) = s
        .get("minimum")
        .and_then(Value::as_f64)
        .filter(|n| *n != 0.0)
    {
        label.push(' ');
        label.push_str(&say("label.minimum", &[("n", &n.to_string())]));
    }
    if let Some(n) = s.get("maximum").and_then(Value::as_f64) {
        label.push(' ');
        label.push_str(&say("label.maximum", &[("n", &n.to_string())]));
    }
    if let Some(n) = s.get("exclusiveMaximum").and_then(Value::as_f64) {
        label.push(' ');
        label.push_str(&say("label.exclusive_maximum", &[("n", &n.to_string())]));
    }
    if let Some(n) = s.get("minItems").and_then(Value::as_u64) {
        label.push(' ');
        label.push_str(&say("label.min_items", &[("n", &n.to_string())]));
    }
    if let Some(n) = s.get("maxItems").and_then(Value::as_u64) {
        label.push(' ');
        label.push_str(&say("label.max_items", &[("n", &n.to_string())]));
    }
    if let Some(n) = s.get("minLength").and_then(Value::as_u64) {
        label.push(' ');
        label.push_str(&say("label.min_length", &[("n", &n.to_string())]));
    }
    if let Some(p) = s.get("pattern").and_then(Value::as_str) {
        label.push(' ');
        label.push_str(&say("label.pattern", &[("pattern", p)]));
    }
    label
}

/// The declared value schema of a MAP (`additionalProperties` as a schema: every
/// key not named is a field of this shape), when the schema has one.
fn map_value(schema: &Value) -> Option<&Value> {
    schema.get("additionalProperties").filter(|v| v.is_object())
}

/// The alternatives an OBJECT schema requires (`anyOf`/`oneOf` whose every entry is
/// only a `required` list): the key (`anyOf` = at least one, `oneOf` = exactly one)
/// and each alternative's field names. `None` when the schema declares none.
pub(crate) fn required_alternatives(schema: &Value) -> Option<(&'static str, Vec<Vec<&str>>)> {
    for key in ["anyOf", "oneOf"] {
        let Some(Value::Array(alts)) = schema.get(key) else {
            continue;
        };
        let groups: Option<Vec<Vec<&str>>> = alts
            .iter()
            .map(|a| {
                let o = a.as_object()?;
                if o.len() != 1 {
                    return None;
                }
                let names: Vec<&str> = o
                    .get("required")?
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                (!names.is_empty()).then_some(names)
            })
            .collect();
        if let Some(g) = groups.filter(|g| !g.is_empty()) {
            return Some((key, g));
        }
    }
    None
}

fn group_text(group: &[&str]) -> String {
    if group.len() == 1 {
        group[0].to_string()
    } else {
        format!("({})", group.join(" + "))
    }
}

/// `one of before_id | ids` — the alternatives, named.
fn alternatives_names(groups: &[Vec<&str>]) -> String {
    groups
        .iter()
        .map(|g| group_text(g))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The constraint as `reflect` shows it, when the schema has one.
fn alternatives_text(schema: &Value) -> Option<String> {
    let (key, groups) = required_alternatives(schema)?;
    let rule = if key == "oneOf" {
        "rule.exactly_one"
    } else {
        "rule.one_of"
    };
    Some(say(rule, &[("names", &alternatives_names(&groups))]))
}

fn base_label(s: &Value, root: &Value) -> String {
    let Some(o) = s.as_object() else {
        return "any".to_string();
    };
    let word = |v: &Value| match v {
        Value::String(t) => format!("'{t}'"),
        other => other.to_string(),
    };
    if let Some(Value::Array(vals)) = o.get("enum") {
        // `null` is said as it is where the value may be left empty, not as a word
        let names: Vec<String> = vals.iter().filter(|v| !v.is_null()).map(word).collect();
        if names.is_empty() {
            // no value at all is allowed, or only `null`
            return if vals.is_empty() {
                say("label.never", &[])
            } else {
                Value::Null.to_string()
            };
        }
        return names.join("|");
    }
    if let Some(one) = o.get("const") {
        return word(one);
    }
    for key in ["anyOf", "oneOf"] {
        if required_alternatives(s).is_some() {
            break;
        }
        if let Some(Value::Array(alts)) = o.get(key) {
            let labels: Vec<String> = alts
                .iter()
                .filter(|a| a.get("type").and_then(Value::as_str) != Some("null"))
                .map(|a| label_in(a, root))
                .collect();
            if !labels.is_empty() {
                return labels.join("|");
            }
        }
    }
    let one = |t: &str| -> String {
        match t {
            "string" => "string".to_string(),
            "integer" => "int".to_string(),
            "number" => "number".to_string(),
            "boolean" => "bool".to_string(),
            "array" => format!(
                "list[{}]",
                o.get("items")
                    .map_or_else(|| "any".to_string(), |i| label_in(i, root))
            ),
            "object" => map_value(s).map_or_else(
                || "object".to_string(),
                |v| format!("map[{}]", label_in(v, root)),
            ),
            other => other.to_string(),
        }
    };
    match o.get("type") {
        Some(Value::String(t)) => one(t),
        Some(Value::Array(ts)) => {
            let labels: Vec<String> = ts
                .iter()
                .filter_map(Value::as_str)
                .filter(|t| *t != "null")
                .map(one)
                .collect();
            if labels.is_empty() {
                "any".to_string()
            } else {
                labels.join("|")
            }
        }
        _ => "any".to_string(),
    }
}

/// The arguments (or fields) a schema declares, in declaration order.
#[must_use]
pub fn args(schema: &Value) -> Vec<Arg> {
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    props
        .iter()
        .map(|(name, p)| Arg {
            name: name.clone(),
            ty: label_in(p, schema),
            required: required.contains(&name.as_str()),
            default: p.get("default").filter(|d| !d.is_null()).cloned(),
            doc: doc_of(p),
        })
        .collect()
}

fn arg_text(a: &Arg) -> String {
    let s = format!("{}:{}", a.name, a.ty);
    if a.required {
        say("arg.required", &[("arg", &s)])
    } else if let Some(d) = &a.default {
        say("arg.default", &[("arg", &s), ("value", &d.to_string())])
    } else {
        say("arg.optional", &[("arg", &s)])
    }
}

/// The argument list, one line: `id:string (req), tier:'a'|'b'?` — `No args` when
/// the verb takes none.
#[must_use]
pub fn arg_list(schema: &Value) -> String {
    let a = args(schema);
    let rule = alternatives_text(schema);
    if a.is_empty() {
        return say("args.none", &[]);
    }
    let list = a.iter().map(arg_text).collect::<Vec<_>>().join(", ");
    match rule {
        Some(r) => say("args.list_with_rule", &[("args", &list), ("rule", &r)]),
        None => say("args.list", &[("args", &list)]),
    }
}

/// Does the schema accept ANY field it does not name, unchecked? Only
/// `deny_unknown_fields` (`additionalProperties: false`) closes a struct, and a map
/// (`additionalProperties` as a schema) checks every other field against its value
/// shape instead.
fn open_ended(schema: &Value) -> bool {
    !matches!(schema.get("additionalProperties"), Some(Value::Bool(false)))
        && map_value(schema).is_none()
}

/// The FIRST SENTENCE of a doc: cut at its first `. ` or end of the first paragraph.
fn first_sentence(doc: &str) -> String {
    let para = doc.split("\n\n").next().unwrap_or("");
    let line = para
        .split('\n')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    let mut depth = 0usize;
    let chars: Vec<char> = line.chars().collect();
    for i in 0..chars.len() {
        match chars[i] {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '.' if depth == 0 && chars.get(i + 1) == Some(&' ') => {
                return chars[..i].iter().collect();
            }
            _ => {}
        }
    }
    line.trim_end_matches('.').to_string()
}

/// One verb as `reflect` shows it: its name and the schema of its
/// arguments — a builtin's (from `verbs!`) or a dynamic one's, rendered alike.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    /// The verb's name.
    pub name: &'a str,
    /// The JSON schema of its arguments.
    pub schema: &'a Value,
}

/// The rows of the declared lists in order, then the dynamic ones; a verb named in
/// an earlier list is not repeated from a later one.
#[must_use]
pub fn rows<'a>(lists: &[&'a [Verb]], dynamic: &'a [DynVerb]) -> Vec<Row<'a>> {
    let mut out: Vec<Row<'a>> = Vec::new();
    for l in lists {
        for v in l.iter() {
            if !out.iter().any(|r| r.name == v.name) {
                out.push(Row {
                    name: v.name,
                    schema: v.schema(),
                });
            }
        }
    }
    for d in dynamic {
        if !out.iter().any(|r| r.name == d.name) {
            out.push(Row {
                name: &d.name,
                schema: &d.schema,
            });
        }
    }
    out
}

/// The verb names of the lists, then the dynamic ones, each once.
#[must_use]
pub fn names<'a>(lists: &[&'a [Verb]], dynamic: &'a [DynVerb]) -> Vec<&'a str> {
    rows(lists, dynamic).into_iter().map(|r| r.name).collect()
}

/// The ONE-LINE tier of a verb: its arguments, then what it does.
#[must_use]
pub fn line(row: &Row) -> String {
    let doc = first_sentence(&doc_of(row.schema));
    let list = arg_list(row.schema);
    if doc.is_empty() {
        list
    } else {
        say("line.with_doc", &[("args", &list), ("doc", &doc)])
    }
}

/// The DETAILED tier of a verb: the whole doc, then every argument with its type,
/// whether it is required or its default, and its description.
#[must_use]
pub fn detail(row: &Row) -> String {
    let mut out = doc_of(row.schema);
    let a = args(row.schema);
    if a.is_empty() {
        out.push_str("\n\n");
        out.push_str(&say("detail.no_args", &[]));
        return out.trim().to_string();
    }
    out.push_str("\n\n");
    out.push_str(&say("detail.args", &[]));
    for x in &a {
        out.push_str("\n  ");
        if x.doc.is_empty() {
            out.push_str(&arg_text(x));
        } else {
            let doc = x.doc.replace('\n', " ");
            out.push_str(&say(
                "detail.arg_doc",
                &[("arg", &arg_text(x)), ("doc", &doc)],
            ));
        }
    }
    if let Some(r) = alternatives_text(row.schema) {
        out.push_str("\n  ");
        out.push_str(&say("detail.rule", &[("rule", &r)]));
    }
    out.trim().to_string()
}

/// `{verb: one line}` for a list of rows — what `reflect` carries as its `verbs` block.
#[must_use]
pub fn lines(rows: &[Row]) -> Value {
    let mut m = Map::new();
    for r in rows {
        m.insert(r.name.to_string(), Value::String(line(r)));
    }
    Value::Object(m)
}

// ─── checking a call ────────────────────────────────────────────────────────

/// Does `v` fit the alternative `leaf` ([`typing::leaves`]) by its own kind: its type,
/// its words, its limits. What an object or a list holds is [`check_value`]'s.
fn matches_leaf(leaf: &Value, v: &Value) -> bool {
    let Some(o) = leaf.as_object() else {
        return true;
    };
    if let Some(Value::Array(vals)) = o.get("enum") {
        return vals.contains(v);
    }
    if let Some(one) = o.get("const") {
        return one == v;
    }
    let within = |n: &serde_json::Number| -> bool {
        let f = n.as_f64().unwrap_or(f64::NAN);
        o.get("minimum")
            .and_then(Value::as_f64)
            .is_none_or(|m| f >= m)
            && o.get("maximum")
                .and_then(Value::as_f64)
                .is_none_or(|m| f <= m)
            && o.get("exclusiveMinimum")
                .and_then(Value::as_f64)
                .is_none_or(|m| f > m)
            && o.get("exclusiveMaximum")
                .and_then(Value::as_f64)
                .is_none_or(|m| f < m)
    };
    let one = |t: &str| -> bool {
        match t {
            "string" => v.as_str().is_some_and(|t| {
                o.get("minLength")
                    .and_then(Value::as_u64)
                    .is_none_or(|m| t.chars().count() as u64 >= m)
                    && o.get("maxLength")
                        .and_then(Value::as_u64)
                        .is_none_or(|m| t.chars().count() as u64 <= m)
                    && o.get("pattern")
                        .and_then(Value::as_str)
                        .is_none_or(|p| pattern_matches(p, t))
            }),
            "boolean" => v.is_boolean(),
            "null" => v.is_null(),
            "integer" => v
                .as_number()
                .is_some_and(|n| (n.is_i64() || n.is_u64()) && within(n)),
            "number" => v.as_number().is_some_and(within),
            "array" => v.as_array().is_some_and(|items| {
                o.get("minItems")
                    .and_then(Value::as_u64)
                    .is_none_or(|m| items.len() as u64 >= m)
                    && o.get("maxItems")
                        .and_then(Value::as_u64)
                        .is_none_or(|m| items.len() as u64 <= m)
            }),
            "object" => v.is_object(),
            _ => true,
        }
    };
    match o.get("type") {
        Some(Value::String(t)) => one(t),
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).any(one),
        _ => true,
    }
}

/// Does `text` match the declared `pattern` (JSON-schema: found anywhere in the
/// text; anchor with `^…$`)? A pattern that is not a valid regex matches nothing:
/// the declaration is wrong and every value is refused by it.
fn pattern_matches(pattern: &str, text: &str) -> bool {
    static CACHE: OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Option<regex::Regex>>>,
    > = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache
        .entry(pattern.to_string())
        .or_insert_with(|| regex::Regex::new(pattern).ok())
        .as_ref()
        .is_some_and(|re| re.is_match(text))
}

/// One thing wrong in a call or a record, at the full path of the part that is wrong
/// (`edits[1].hunks`, `can.$parent.call[0]`).
#[derive(Debug)]
struct Fault {
    /// The refusal's code.
    code: &'static str,
    /// The path.
    at: String,
    /// What is wrong there.
    why: Why,
}

#[derive(Debug)]
enum Why {
    /// Not declared.
    Unknown,
    /// Declared as required, not given.
    Missing,
    /// Not of its declaration: what that is, and what was given.
    Type { want: String, got: String },
    /// Fits more than one of the shapes where one is taken: what was given.
    Shape { got: &'static str },
    /// A rule over several arguments, said whole.
    Rule(String),
}

impl Fault {
    /// The fault as a line about a verb's argument.
    fn of_argument(&self) -> String {
        let arg = fantastic_bundle::quote_str(&self.at);
        match &self.why {
            Why::Unknown => say("check.unknown", &[("arg", &arg)]),
            Why::Missing => say("check.missing", &[("arg", &arg)]),
            Why::Type { want, got } => {
                say("check.type", &[("arg", &arg), ("want", want), ("got", got)])
            }
            Why::Shape { got } => say("check.one_shape", &[("arg", &arg), ("got", got)]),
            Why::Rule(rule) => rule.clone(),
        }
    }

    /// The fault as a line about a field of a record of `bundle`.
    fn of_field(&self, bundle: &str) -> String {
        let field = fantastic_bundle::quote_str(&self.at);
        match &self.why {
            Why::Unknown => say("record.unknown", &[("bundle", bundle), ("field", &field)]),
            Why::Missing => say("record.missing", &[("bundle", bundle), ("field", &field)]),
            Why::Type { want, got } => say(
                "record.type",
                &[("field", &field), ("want", want), ("got", got)],
            ),
            Why::Shape { .. } | Why::Rule(_) => self.of_argument(),
        }
    }
}

/// How much of a text that is not its argument's type a refusal repeats.
const GOT_CHARS: usize = 60;

/// What was given, as a refusal says it: a text by its first characters on one line,
/// anything else by its kind. A value whose declaration is `writeOnly` (a secret) is
/// never repeated.
fn got(secret: bool, v: &Value) -> String {
    match v {
        Value::String(s) if !secret => {
            let shown: String = s
                .chars()
                .take(GOT_CHARS)
                .flat_map(|c| {
                    let plain = (!c.is_control()).then_some(c);
                    let spelled = c.is_control().then(|| c.escape_default());
                    plain.into_iter().chain(spelled.into_iter().flatten())
                })
                .collect();
            let key = if s.chars().nth(GOT_CHARS).is_some() {
                "got.text_cut"
            } else {
                "got.text"
            };
            say(key, &[("text", &shown)])
        }
        other => fantastic_bundle::py_type_name(other).to_string(),
    }
}

/// What a value is to be, as a refusal says it: its type with its limits, and `null`
/// where that is taken too.
pub(crate) fn wanted(schema: &Value, root: &Value) -> String {
    let label = label_in(schema, root);
    let null = typing::leaves(schema, root)
        .iter()
        .any(|l| typing::takes_null(l));
    if null && label != "any" {
        either(&[&label, "null"])
    } else {
        label
    }
}

/// The reply of a call with `faults`, in the order they stand: one line each, the code
/// and the argument of the first, and the verb's real argument list.
fn refuse_args(verb: &str, faults: &[Fault], schema: &Value) -> Value {
    let first = &faults[0];
    let lines: Vec<String> = faults
        .iter()
        .map(|f| {
            say(
                "refuse.reason",
                &[("verb", verb), ("why", &f.of_argument())],
            )
        })
        .collect();
    let list = arg_list(schema);
    let hint = match args(schema)
        .into_iter()
        .find(|a| a.name == first.at && !a.doc.is_empty())
    {
        Some(a) => say(
            "refuse.hint_with_doc",
            &[
                ("verb", verb),
                ("args", &list),
                ("arg", &first.at),
                ("doc", &a.doc.replace('\n', " ")),
            ],
        ),
        None => say("refuse.hint", &[("verb", verb), ("args", &list)]),
    };
    let mut r = refusal_hint(first.code, lines.join("\n"), hint);
    with(&mut r, "arg", json!(first.at));
    with(&mut r, "verb", json!(verb));
    r
}

/// The shape of an agent id: one safe path segment (no separator, no `|`, not hidden,
/// no `..`, not all digits). Every verb that takes an id declares this same pattern on
/// the field; data read from a file (a record, a blueprint) is checked against it by
/// [`check_agent_id`], the one engine.
pub const AGENT_ID_PATTERN: &str = r"^[0-9]*[^/\\|.0-9](?:[^/\\|.]|\.[^/\\|.])*\.?$";

/// Check an agent id that came from data, not a call, against [`AGENT_ID_PATTERN`]
/// through the validation engine. `arg` names the field in the refusal.
///
/// # Errors
/// The engine's refusal, naming `verb` and `arg`.
pub fn check_agent_id(verb: &str, arg: &str, id: &str) -> Result<(), Value> {
    let schema = json!({"type": "object", "required": [arg],
        "properties": {arg: {"type": "string", "pattern": AGENT_ID_PATTERN}}});
    validate(verb, &schema, &json!({ arg: id })).map(|_| ())
}

/// Read and check the ARGUMENTS of one call by a schema — the ONE validation engine,
/// builtin and dynamic verbs alike. `Ok` carries the arguments; `Err` the refusal, by
/// argument name, with the verb's real argument list.
///
/// Order: a text where the schema declares another type is READ as that type
/// ([`crate::typing`]); then every argument is judged — unknown, wrongly typed, over a
/// limit, in the order written, then the missing ones — and every fault is told; then
/// the declared defaults are put in.
pub fn validate(name: &str, schema: &Value, payload: &Value) -> Result<Value, Value> {
    check(name, schema, payload).map(Args::into_value)
}

/// The ARGUMENTS of one call, checked: the payload's own map read in place
/// (its `type` skipped), or — only when a text was read as its declared type or a
/// declared default fills a gap — an owned copy carrying them.
#[derive(Debug)]
pub enum Args<'a> {
    /// The payload as sent: nothing to add.
    Borrowed(&'a Map<String, Value>),
    /// The arguments read and with the declared defaults put in.
    Owned(Map<String, Value>),
}

impl Args<'_> {
    /// Decode into the declared struct, once — from the payload in place when
    /// nothing was added. A decode that fails means the struct and its schema
    /// disagree ([`unparsed`]).
    ///
    /// # Errors
    /// The `unparsed` refusal.
    pub fn decode<T: serde::de::DeserializeOwned>(self, verb: &str) -> Result<T, Value> {
        match self {
            Self::Owned(m) => serde_json::from_value::<T>(Value::Object(m)),
            Self::Borrowed(m) => T::deserialize(serde::de::value::MapDeserializer::<
                _,
                serde_json::Error,
            >::new(
                m.iter()
                    .filter(|(k, _)| k.as_str() != "type")
                    .map(|(k, v)| (k.as_str(), v)),
            )),
        }
        .map_err(|e| unparsed(verb, &e.to_string()))
    }

    /// The arguments of a payload nothing else holds, taken out of it: its own
    /// map, `type` removed.
    #[must_use]
    pub fn taken(payload: Value) -> Args<'static> {
        match payload {
            Value::Object(mut m) => {
                m.shift_remove("type");
                Args::Owned(m)
            }
            _ => Args::Owned(Map::new()),
        }
    }

    /// The arguments as an owned object (no `type`).
    #[must_use]
    pub fn into_value(self) -> Value {
        match self {
            Self::Owned(m) => Value::Object(m),
            Self::Borrowed(m) => {
                let mut m = m.clone();
                m.shift_remove("type");
                Value::Object(m)
            }
        }
    }
}

/// [`validate`] without copying the payload: an owned copy is made only when a text is
/// read as its declared type or a declared default must be put in.
///
/// # Errors
/// The refusal, as [`validate`] answers it.
pub fn check<'a>(name: &str, schema: &Value, payload: &'a Value) -> Result<Args<'a>, Value> {
    let top = typing::whole(schema, schema);
    let nothing = Map::new();
    let given = payload.as_object();
    let read = typing::read_object(&top, schema, given.unwrap_or(&nothing), true);
    let raw = read.as_ref().or(given).unwrap_or(&nothing);
    let mut faults = Vec::new();
    Look {
        root: schema,
        out: &mut faults,
    }
    .object("", &top, raw, true);
    if !faults.is_empty() {
        return Err(refuse_args(name, &faults, &top));
    }
    match given {
        Some(given) if read.is_none() && !needs_defaults(&top, schema, given, true) => {
            Ok(Args::Borrowed(given))
        }
        _ => {
            let mut raw = read.or_else(|| given.cloned()).unwrap_or_default();
            raw.shift_remove("type");
            apply_defaults(&top, schema, &mut raw);
            Ok(Args::Owned(raw))
        }
    }
}

/// Refuse the values of `payload` that are not what `schema` declares them, read
/// first — and nothing else of the call: what is unknown or missing is the agent's to say.
///
/// # Errors
/// The refusal, as [`validate`] words it.
pub(crate) fn wrong_types(
    name: &str,
    schema: &Value,
    payload: &Map<String, Value>,
) -> Result<(), Value> {
    let top = typing::whole(schema, schema);
    let read = typing::read_object(&top, schema, payload, true);
    let mut faults = Vec::new();
    Look {
        root: schema,
        out: &mut faults,
    }
    .object("", &top, read.as_ref().unwrap_or(payload), true);
    faults.retain(|f| matches!(f.why, Why::Type { .. }));
    if faults.is_empty() {
        return Ok(());
    }
    Err(refuse_args(name, &faults, &top))
}

/// Would [`apply_defaults`] put anything into `raw` (`top`: the payload's own
/// map, whose `type` is no argument)?
fn needs_defaults(schema: &Value, root: &Value, raw: &Map<String, Value>, top: bool) -> bool {
    let props = schema.get("properties").and_then(Value::as_object);
    let below = |p: &Value, v: &Value| match v {
        Value::Object(inner) => typing::shape_of(p, root, inner)
            .is_some_and(|shape| needs_defaults(&shape, root, inner, false)),
        _ => false,
    };
    if let Some(props) = props {
        for (k, p) in props {
            match raw.get(k) {
                None => {
                    if p.get("default").is_some_and(|d| !d.is_null()) {
                        return true;
                    }
                }
                Some(v) => {
                    if below(p, v) {
                        return true;
                    }
                }
            }
        }
    }
    if let Some(value_schema) = map_value(schema) {
        for (k, v) in raw {
            if (top && k == "type") || props.is_some_and(|p| p.contains_key(k)) {
                continue;
            }
            if below(value_schema, v) {
                return true;
            }
        }
    }
    false
}

/// Put the declared DEFAULT of every argument the call left out (an argument is
/// part of the API, shown by `reflect` as `(default …)`); a nested declared object
/// and the values of a map are filled the same way. Runs after the check, so only
/// a call that passed is completed.
fn apply_defaults(schema: &Value, root: &Value, raw: &mut Map<String, Value>) {
    let below = |p: &Value, v: &mut Value| {
        if let Value::Object(inner) = v {
            if let Some(shape) = typing::shape_of(p, root, inner) {
                apply_defaults(&shape, root, inner);
            }
        }
    };
    let props = schema.get("properties").and_then(Value::as_object);
    if let Some(props) = props {
        for (k, p) in props {
            match raw.get_mut(k) {
                None => {
                    if let Some(d) = p.get("default").filter(|d| !d.is_null()) {
                        raw.insert(k.clone(), d.clone());
                    }
                }
                Some(v) => below(p, v),
            }
        }
    }
    if let Some(value_schema) = map_value(schema) {
        for (k, v) in raw.iter_mut() {
            if !props.is_some_and(|p| p.contains_key(k)) {
                below(value_schema, v);
            }
        }
    }
}

/// Does `v` fit `schema` (a part of `root`) whole, what it holds included?
pub(crate) fn fits(schema: &Value, root: &Value, v: &Value) -> bool {
    let mut out = Vec::new();
    Look {
        root,
        out: &mut out,
    }
    .value("", schema, false, v);
    out.is_empty()
}

/// The walk that judges a value by its declaration and writes down every fault with
/// its full path. `root` is the schema a `$ref` points into.
struct Look<'a> {
    root: &'a Value,
    out: &'a mut Vec<Fault>,
}

impl Look<'_> {
    fn fault(&mut self, code: &'static str, at: &str, why: Why) {
        self.out.push(Fault {
            code,
            at: at.to_string(),
            why,
        });
    }

    /// One value against its schema: an object by the fields of its shape, a list item
    /// by item, anything else by its type. `secret`: a declaration above is `writeOnly`.
    fn value(&mut self, at: &str, schema: &Value, secret: bool, v: &Value) {
        let secret = secret || schema.get("writeOnly") == Some(&Value::Bool(true));
        let root = self.root;
        let leaves = typing::leaves(schema, root);
        let before = self.out.len();
        match v {
            Value::Object(inner) => {
                let shapes: Vec<&Value> = leaves
                    .iter()
                    .map(AsRef::as_ref)
                    .filter(|l| typing::is_shape(l))
                    .collect();
                match shapes[..] {
                    [] => {}
                    [one] => return self.object(at, one, inner, false),
                    _ => return self.shapes(at, schema, &shapes, inner),
                }
            }
            Value::Array(items) => {
                if let Some(list) = typing::list_of(schema, root, items) {
                    for (i, x) in items.iter().enumerate() {
                        if let Some(item) = typing::item_of(&list, i) {
                            self.value(&format!("{at}[{i}]"), item, secret, x);
                        }
                    }
                }
            }
            _ => {}
        }
        // an item that is wrong is the fault, not the list that holds it
        if self.out.len() == before && !leaves.iter().any(|l| matches_leaf(l, v)) {
            let why = Why::Type {
                want: wanted(schema, root),
                got: got(secret, v),
            };
            self.fault(BAD_ARG, at, why);
        }
    }

    /// An object against several shapes: `oneOf` takes exactly one, `anyOf` at least
    /// one. When none fits, the faults are those of the shape whose required fields it
    /// gives (the one naming most of them), else of the first: a value that fits no
    /// shape is a bad argument, even when that shape lacks a field.
    fn shapes(&mut self, at: &str, schema: &Value, shapes: &[&Value], inner: &Map<String, Value>) {
        let mut fitting = 0;
        let mut meant: Option<(usize, Vec<Fault>)> = None;
        for shape in shapes {
            let mut out = Vec::new();
            Look {
                root: self.root,
                out: &mut out,
            }
            .object(at, shape, inner, false);
            if out.is_empty() {
                fitting += 1;
                continue;
            }
            let gives = typing::gives(shape, inner);
            if meant.as_ref().is_none_or(|(best, _)| gives > *best) {
                meant = Some((gives, out));
            }
        }
        let only_one = typing::whole(schema, self.root).get("oneOf").is_some();
        match fitting {
            0 => self.out.extend(
                meant
                    .into_iter()
                    .flat_map(|(_, faults)| faults)
                    .map(|f| Fault { code: BAD_ARG, ..f }),
            ),
            1 => {}
            _ if only_one => {
                let got = fantastic_bundle::py_type_name(&Value::Object(Map::new()));
                self.fault(BAD_ARG, at, Why::Shape { got });
            }
            _ => {}
        }
    }

    /// One object against its schema ([`typing::whole`]): each field in the order it is
    /// written — unknown, or judged by its declaration — then the missing ones, a nested
    /// part under its dotted path (`record.id`). `call`: `raw` is a payload, whose own
    /// `type` is its verb, not an argument.
    fn object(&mut self, at: &str, schema: &Value, raw: &Map<String, Value>, call: bool) {
        let dotted = |k: &str| {
            if at.is_empty() {
                k.to_string()
            } else {
                format!("{at}.{k}")
            }
        };
        let props = schema.get("properties").and_then(Value::as_object);
        let open = open_ended(schema);
        let secret = schema.get("writeOnly") == Some(&Value::Bool(true));
        for (k, v) in raw.iter().filter(|(k, _)| !(call && *k == "type")) {
            // a MAP: a field not named is one entry, checked by the declared value shape
            match props.and_then(|p| p.get(k)).or_else(|| map_value(schema)) {
                Some(p) => self.value(&dotted(k), p, secret, v),
                None if open => {}
                None => self.fault(BAD_ARG, &dotted(k), Why::Unknown),
            }
        }
        if let Some(Value::Array(req)) = schema.get("required") {
            for r in req.iter().filter_map(Value::as_str) {
                // ABSENT is not sent: a value sent is judged by its declaration
                if !raw.contains_key(r) {
                    self.fault(MISSING_ARG, &dotted(r), Why::Missing);
                }
            }
        }
        if let Some((key, groups)) = required_alternatives(schema) {
            let n = groups
                .iter()
                .filter(|g| g.iter().all(|f| raw.contains_key(*f)))
                .count();
            let names = alternatives_names(&groups);
            if n == 0 {
                let rule = say("rule.one_of", &[("names", &names)]);
                self.fault(MISSING_ARG, &dotted(&names), Why::Rule(rule));
            } else if key == "oneOf" && n > 1 {
                let rule = say("check.only_one", &[("names", &names)]);
                self.fault(BAD_ARG, &dotted(&names), Why::Rule(rule));
            }
        }
    }
}

/// The schema of a call carried as an argument (`schedule`'s stored call, `send`'s
/// payload): an object whose `type` is the verb the target answers. Used through
/// `#[schemars(schema_with = "fantastic_kernel::verbs::call_with_type")]`.
pub fn call_with_type(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    serde_json::from_value(serde_json::json!({
        "type": "object",
        "required": ["type"],
        "properties": {
            "type": {"type": "string", "minLength": 1}
        }
    }))
    .expect("a call schema")
}

/// The typed form of a call an agent's entry ALREADY checked (the agent answered
/// it): the arguments, decoded into the declared struct. A decode that fails means
/// the struct and its schema disagree.
pub fn decode<T: serde::de::DeserializeOwned>(verb: &str, payload: &Value) -> Result<T, Value> {
    serde_json::from_value::<T>(args_of(payload)).map_err(|e| unparsed(verb, &e.to_string()))
}

/// The refusal for arguments the schema accepted and the declared struct could not
/// decode: the struct and its schema disagree, which is a bug in the declaration,
/// never a second round of validation.
#[doc(hidden)]
#[must_use]
pub fn unparsed(verb: &str, why: &str) -> Value {
    refusal_hint(
        BAD_ARG,
        crate::refusal::text("unparsed", &[("verb", verb), ("why", why)]),
        crate::refusal::text("unparsed.hint", &[("verb", verb)]),
    )
}

/// `unknown verb 'X'; <agent> answers: a, b, c` — the refusal for a verb not in the
/// list. `verb` is the call's raw `type` (`null` when absent), echoed as sent.
/// `answers` are the verb names the agent takes.
#[must_use]
pub fn unknown_verb(agent: &str, verb: &Value, answers: &[&str]) -> Value {
    // The line a TREE VERB acts by (`create`/`update`/`delete`) sent to an agent:
    // the root's verb, on that agent as its operand. The tree verbs themselves
    // never get here — `send` answers them `not_here` before any handler runs.
    let hint = match verb.as_str() {
        Some("create") => crate::refusal::text(
            "unknown_verb.hint_create",
            &[("root", RESERVED_ID), ("agent", agent)],
        ),
        Some("update") => crate::refusal::text(
            "unknown_verb.hint_update",
            &[("root", RESERVED_ID), ("agent", agent)],
        ),
        Some("delete") => crate::refusal::text(
            "unknown_verb.hint_delete",
            &[("root", RESERVED_ID), ("agent", agent)],
        ),
        _ => crate::refusal::text("unknown_verb.hint", &[("agent", agent)]),
    };
    let mut r = refusal_hint(
        UNHANDLED,
        crate::refusal::text(
            "unknown_verb",
            &[
                ("verb", &fantastic_bundle::py_repr_value(verb)),
                ("agent", agent),
                ("answers", &answers.join(", ")),
            ],
        ),
        hint,
    );
    with(&mut r, "verb", verb.clone());
    r
}

fn verb_name(payload: &Value) -> Option<&str> {
    payload.get("type").and_then(Value::as_str)
}

/// Resolve a call among BUILTIN verbs only (searched in order — the bundle's first,
/// then the verbs every agent answers) and check its arguments: the verb's name and
/// the arguments. The entry `verbs!` generates for a bundle with no dynamic verbs.
pub fn resolve_builtin<'a>(
    agent: &str,
    payload: &'a Value,
    lists: &[&'static [Verb]],
) -> Result<(&'static str, Args<'a>), Value> {
    let found =
        verb_name(payload).and_then(|n| lists.iter().find_map(|l| l.iter().find(|v| v.name == n)));
    let Some(v) = found else {
        return Err(unknown_verb(
            agent,
            payload.get("type").unwrap_or(&Value::Null),
            &names(lists, &[]),
        ));
    };
    Ok((v.name, check(v.name, v.schema(), payload)?))
}

/// Resolve a call among the builtin verbs and the agent's DYNAMIC ones (a builtin
/// of the same name wins) and check its arguments with the same engine. The entry
/// `verbs!{ dynamic; … }` generates.
pub fn resolve<'a>(
    agent: &str,
    payload: &'a Value,
    lists: &[&'static [Verb]],
    dynamic: &[DynVerb],
) -> Result<Resolved<'a>, Value> {
    let name = verb_name(payload);
    if let Some(n) = name {
        if lists.iter().any(|l| l.iter().any(|v| v.name == n)) {
            let (vname, args) = resolve_builtin(agent, payload, lists)?;
            return Ok(Resolved::Builtin(vname, args));
        }
        if let Some(d) = dynamic.iter().find(|d| d.name == n) {
            let args = validate(&d.name, &d.schema, payload)?;
            return Ok(Resolved::Dynamic(DynCall {
                name: d.name.clone(),
                args,
            }));
        }
    }
    Err(unknown_verb(
        agent,
        payload.get("type").unwrap_or(&Value::Null),
        &names(lists, dynamic),
    ))
}

/// [`resolve_builtin`] of a payload nothing else holds: the same checks and
/// answers, then the arguments TAKEN out of the payload (its `type` dropped) —
/// moved into the typed call, never copied.
///
/// # Errors
/// The refusal, as [`resolve_builtin`] answers it.
pub fn resolve_builtin_taken(
    agent: &str,
    payload: Value,
    lists: &[&'static [Verb]],
) -> Result<(&'static str, Args<'static>), Value> {
    let (vname, filled) = match resolve_builtin(agent, &payload, lists)? {
        (vname, Args::Owned(m)) => (vname, Some(m)),
        (vname, Args::Borrowed(_)) => (vname, None),
    };
    Ok((
        vname,
        filled.map_or_else(|| Args::taken(payload), Args::Owned),
    ))
}

/// [`resolve`] of a payload nothing else holds — see [`resolve_builtin_taken`].
///
/// # Errors
/// The refusal, as [`resolve`] answers it.
pub fn resolve_taken(
    agent: &str,
    payload: Value,
    lists: &[&'static [Verb]],
    dynamic: &[DynVerb],
) -> Result<Resolved<'static>, Value> {
    let (vname, filled) = match resolve(agent, &payload, lists, dynamic)? {
        Resolved::Dynamic(call) => return Ok(Resolved::Dynamic(call)),
        Resolved::Builtin(vname, Args::Owned(m)) => (vname, Some(m)),
        Resolved::Builtin(vname, Args::Borrowed(_)) => (vname, None),
    };
    Ok(Resolved::Builtin(
        vname,
        filled.map_or_else(|| Args::taken(payload), Args::Owned),
    ))
}

/// The fields of a record patch READ by what declares them — the bundle's own record
/// (`own`), then what the kernel declares for every record (`common`): a text where a
/// field declares another type becomes that type, a list or an object part by part.
/// `None` when there is nothing to read. Nothing is refused here ([`check_record`]).
#[must_use]
pub fn read_record(
    fields: &Map<String, Value>,
    common: &RecordDecl,
    own: &RecordDecl,
) -> Option<Map<String, Value>> {
    let mut out: Option<Map<String, Value>> = None;
    for schema in [own.schema(), common.schema()] {
        let now = out.as_ref().unwrap_or(fields);
        if let Some(read) = typing::read_object(schema, schema, now, false) {
            out = Some(read);
        }
    }
    out
}

/// Read and check the FIELDS of a record patch (`create_agent` / `update_agent`) by what
/// the kernel declares for every record (`common`) and the bundle's own record
/// (`own`) — the SHARED ENTRY a bundle's [`Bundle::check_record`](crate::Bundle::check_record)
/// runs, so the target's bundle judges the fields, never the kernel. `Ok` carries the
/// fields as their declarations type them ([`read_record`]).
///
/// First the SUBSTRATE WIRING no record may carry (`root_path`, `ctx`, `parent`,
/// `handler_module`, fixed at create, and `parent_id`, the tree's). Then, field by field, a field neither record names is refused by name,
/// with both lists; a known one must be of its type. A freeform record (`own.open`)
/// accepts any field the common record does not own.
///
/// # Errors
/// The refusal naming every field that is wrong.
pub fn check_record(
    verb: &str,
    bundle: &str,
    fields: &Map<String, Value>,
    common: &RecordDecl,
    own: &RecordDecl,
) -> Result<Map<String, Value>, Value> {
    // REFUSED, not silently skipped.
    // `handler_module` is fixed at create:
    // swapping it would leave a live agent whose in-process state belongs to the OLD
    // bundle. The reserved keys name substrate wiring; dropping them without a word
    // would let the caller believe a change had landed that never did.
    let mut reserved: Vec<&str> = crate::agent::RESERVED_RECORD_KEYS.to_vec();
    reserved.sort_unstable();
    for k in ["handler_module", "parent_id"].into_iter().chain(reserved) {
        if fields.contains_key(k) {
            return Err(crate::refusal::bad(
                verb,
                k,
                &say("record.reserved.want", &[]),
            ));
        }
    }
    let fields = read_record(fields, common, own).unwrap_or_else(|| fields.clone());
    let schemas = [common.schema(), own.schema()];
    let mut faults: Vec<Fault> = Vec::new();
    for (k, v) in &fields {
        // a field is judged by EVERY declaration that names it (the common record's and
        // the bundle's own): a bundle may narrow what the common record allows
        let mut known = own.open;
        for schema in schemas {
            let Some(p) = schema.get("properties").and_then(|p| p.get(k)) else {
                continue;
            };
            known = true;
            let before = faults.len();
            Look {
                root: schema,
                out: &mut faults,
            }
            .value(k, p, false, v);
            if faults.len() > before {
                break;
            }
        }
        if !known {
            faults.push(Fault {
                code: BAD_ARG,
                at: k.clone(),
                why: Why::Unknown,
            });
        }
    }
    // a record is BORN with the fields its bundle requires
    if verb == "create_agent" {
        for schema in schemas {
            if let Some(Value::Array(req)) = schema.get("required") {
                for r in req.iter().filter_map(Value::as_str) {
                    if !fields.contains_key(r) {
                        faults.push(Fault {
                            code: MISSING_ARG,
                            at: r.to_string(),
                            why: Why::Missing,
                        });
                    }
                }
            }
        }
    }
    let Some(first) = faults.first() else {
        return Ok(fields);
    };
    let lines: Vec<String> = faults
        .iter()
        .map(|f| {
            say(
                "refuse.reason",
                &[("verb", verb), ("why", &f.of_field(bundle))],
            )
        })
        .collect();
    let takes: Vec<String> = schemas
        .iter()
        .flat_map(|s| args(s))
        .map(|a| arg_text(&a))
        .collect();
    let mut r = refusal_hint(
        first.code,
        lines.join("\n"),
        say(
            "record.takes",
            &[("bundle", bundle), ("fields", &takes.join(", "))],
        ),
    );
    with(&mut r, "arg", json!(first.at));
    with(&mut r, "verb", json!(verb));
    Err(r)
}

/// The record's fields as the catalog shape (`{fields:[{name, type, required,
/// default?, hint}]}`) `reflect bundles=all` lists per bundle.
#[must_use]
pub fn record_fields(decl: &RecordDecl) -> Value {
    let fields: Vec<Value> = args(decl.schema())
        .into_iter()
        .map(|a| {
            let mut f =
                json!({"name": a.name, "type": a.ty, "required": a.required, "hint": a.doc});
            if let Some(d) = a.default {
                f["default"] = d;
            }
            f
        })
        .collect();
    json!({ "fields": fields, "open": decl.open })
}

#[cfg(test)]
mod label_bounds {
    use super::label_in;
    use serde_json::json;

    /// A field that may hold no value is said to be absent; one that may hold only `null`, null.
    #[test]
    fn a_field_with_no_value_allowed_is_said_absent() {
        let s = json!({"enum": []});
        assert_eq!(label_in(&s, &s), "absent");
        let s = json!({"enum": [null]});
        assert_eq!(label_in(&s, &s), "null");
    }

    #[test]
    fn a_bounded_number_names_both_ends() {
        let s = json!({"type": "integer", "minimum": 1, "maximum": 100});
        assert_eq!(label_in(&s, &s), "int >= 1 <= 100");
        let s = json!({"type": "number", "exclusiveMinimum": 0, "exclusiveMaximum": 5});
        assert_eq!(label_in(&s, &s), "number > 0 < 5");
        // and is judged by both: the ends themselves are outside
        for (n, fits) in [(0.0, false), (0.5, true), (5.0, false), (7.0, false)] {
            assert_eq!(super::matches_leaf(&s, &json!(n)), fits, "{n}");
        }
    }

    /// Shapes told apart by their `type`: a nested object is of the one its `type` names —
    /// no other shape's default is put in, and its texts are read by that shape.
    #[test]
    fn a_nested_type_tells_the_shape() {
        let shape = json!({"oneOf": [
            {"type": "object", "required": ["type"], "properties": {
                "type": {"const": "a"}, "n": {"type": "string"},
                "size": {"type": "integer", "default": 10}}},
            {"type": "object", "required": ["type"], "properties": {
                "type": {"const": "b"}, "n": {"type": "integer"}}}
        ]});
        let schema = json!({"type": "object", "properties": {
            "one": shape, "many": {"type": "array", "items": shape}}});
        let given = json!({"type": "put", "one": {"type": "b", "n": "5"},
                           "many": [{"type": "b", "n": "6"}, {"type": "a", "n": "7"}]});
        assert_eq!(
            super::validate("put", &schema, &given),
            Ok(json!({"one": {"type": "b", "n": 5},
                      "many": [{"type": "b", "n": 6}, {"type": "a", "n": "7"}]}))
        );
        let given = json!({"type": "put", "one": {"type": "b"}});
        assert_eq!(
            super::validate("put", &schema, &given),
            Ok(json!({"one": {"type": "b"}}))
        );
    }
}

#[cfg(test)]
mod borrowed_args {
    use super::*;
    use serde_json::json;

    /// The borrowed check answers what the copying `validate` answers — the same
    /// arguments (defaults put in) or the same refusal — for every verb the kernel
    /// and every agent declare.
    #[test]
    fn check_answers_what_validate_answers() {
        let payloads = [
            json!({}),
            json!({"x_unknown": 1}),
            json!({"id": "a1", "parent_id": "kernel", "handler_module": "m"}),
            json!({"tree": "ids", "tier": "detailed", "part": "schema", "verb": "send", "limit": 2}),
            json!({"tree": 5}),
            json!("not an object"),
        ];
        for list in [
            crate::declared::kernel::VERBS,
            crate::declared::common::VERBS,
        ] {
            for v in list {
                for p in &payloads {
                    let mut payload = p.clone();
                    if let Some(m) = payload.as_object_mut() {
                        m.shift_insert(0, "type".into(), json!(v.name));
                    }
                    let want = validate(v.name, v.schema(), &payload);
                    let got = check(v.name, v.schema(), &payload).map(Args::into_value);
                    assert_eq!(got, want, "{} {payload}", v.name);
                    // U16: a payload nothing else holds — taken, not copied — answers
                    // the same arguments and the same refusal
                    let taken = resolve_builtin_taken("a", payload.clone(), &[list])
                        .map(|(_, a)| a.into_value());
                    let borrowed =
                        resolve_builtin("a", &payload, &[list]).map(|(_, a)| a.into_value());
                    assert_eq!(taken, borrowed, "{} {payload}", v.name);
                    let taken = match resolve_taken("a", payload.clone(), &[list], &[]) {
                        Ok(Resolved::Builtin(_, a)) => Ok(a.into_value()),
                        Ok(Resolved::Dynamic(_)) => panic!("no dynamic verb"),
                        Err(e) => Err(e),
                    };
                    assert_eq!(taken, borrowed, "{} {payload}", v.name);
                }
            }
        }
    }

    /// Decoding in place gives the struct a copy gives.
    #[test]
    fn a_borrowed_decode_equals_the_owned_one() {
        let v = crate::declared::common::VERBS
            .iter()
            .find(|v| v.name == "reflect")
            .unwrap();
        for payload in [
            json!({"type": "reflect"}),
            json!({"type": "reflect", "tree": "ids", "tier": "detailed", "part": "schema", "verb": "send", "limit": 3}),
        ] {
            let owned: crate::declared::common::Reflect =
                serde_json::from_value(validate(v.name, v.schema(), &payload).unwrap()).unwrap();
            let args = check(v.name, v.schema(), &payload).unwrap();
            let borrowed: crate::declared::common::Reflect = args.decode(v.name).unwrap();
            assert_eq!(format!("{borrowed:?}"), format!("{owned:?}"), "{payload}");
        }
        // with nothing to add, the payload is read in place
        let p = json!({"type": "append", "rows": [{"id": 1, "n": 1.5}]});
        let schema = json!({"type": "object", "required": ["rows"], "properties": {"rows": {"type": "array"}}});
        assert!(matches!(
            check("append", &schema, &p).unwrap(),
            Args::Borrowed(_)
        ));
    }
}

#[cfg(test)]
mod validator_texts_tests {
    // The code that says the validator texts: every key it names is in
    // `res/validator.txt`, and every key there is named by it.
    const SOURCES: [&str; 3] = [
        include_str!("verbs.rs"),
        include_str!("docs.rs"),
        include_str!("typing.rs"),
    ];

    #[test]
    fn every_validator_text_is_said_and_every_said_key_exists() {
        let keys: Vec<&str> = super::VALIDATOR_TEXTS.keys().collect();
        for key in &keys {
            let quoted = format!("\"{key}\"");
            assert!(
                SOURCES.iter().any(|s| s.contains(&quoted)),
                "res/validator.txt: no code says {key}"
            );
        }
        for src in SOURCES {
            for (at, _) in src.match_indices("say(\"") {
                let rest = &src[at + 5..];
                let key = &rest[..rest.find('"').expect("a closing quote")];
                assert!(
                    keys.contains(&key),
                    "say({key:?}) names no key of res/validator.txt"
                );
            }
        }
    }

    #[test]
    fn either_joins_with_or() {
        assert_eq!(super::either(&[]), "");
        assert_eq!(super::either(&["integer"]), "integer");
        assert_eq!(
            super::either(&["integer", "null", "string"]),
            "integer or null or string"
        );
    }
}
