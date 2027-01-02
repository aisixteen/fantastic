//! THE CALLS A MODEL WRITES, DECLARED as any agent's verbs are: one struct per tool, its
//! fields the arguments. They are read by the one parser every agent has
//! ([`fantastic_kernel::verbs::validate`]): an argument that came as text is read as its
//! declared type, and a wrong one is refused by its path, with the same words.
//!
//! A `send` is declared by its routing: its payload is the called agent's, whose own entry
//! reads it.

use fantastic_kernel::declared::IdOrName;
use fantastic_kernel::verbs::{unparsed, validate, Verb};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{Map, Value};

/// One agent or several.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Recipients {
    /// One.
    One(String),
    /// Several.
    Many(Vec<String>),
}

/// Where a call goes, where its reply goes, and how it is run.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Send {
    /// The agent called.
    pub target_id: Option<String>,
    /// Several agents, each called with the same payload.
    pub to: Option<Recipients>,
    /// The id of the message this one answers.
    pub re: Option<IdOrName>,
    /// Who gets the reply: absent, the caller; null, nobody.
    pub reply_to: Option<String>,
    /// What the call is for, in one line.
    pub title: Option<String>,
    /// How long the call may take, in seconds.
    pub timeout: Option<f64>,
    /// How often a failed call is run again.
    pub retries: Option<u32>,
    /// The name of the execution.
    pub id: Option<IdOrName>,
}

/// Keep something of a reply that will fold.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Keep {
    /// The id of the reply.
    pub of: i64,
    /// What to keep of it.
    pub summary: String,
}

/// Answer the inquiry this agent was sent.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InquiryAnswer {
    /// The answer.
    pub answer: String,
}

/// Say in one line what is done now.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineSummary {
    /// The line.
    pub text: String,
}

/// Say that the task is completed.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Done {}

/// End the work as one that cannot be done.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    /// Why.
    pub reason: String,
}

/// A tool's declaration.
pub trait Tool: DeserializeOwned {
    /// Its name and its arguments.
    fn declared() -> &'static Verb;
}

macro_rules! tools {
    ($($name:literal => $ty:ident),+ $(,)?) => {
        $(impl Tool for $ty {
            fn declared() -> &'static Verb {
                static VERB: Verb = Verb::of::<$ty>($name, &crate::TOOL_TEXTS);
                &VERB
            }
        })+
    };
}

tools! {
    "send" => Send,
    "keep" => Keep,
    "inquiry_answer" => InquiryAnswer,
    "line_summary" => LineSummary,
    "done" => Done,
    "stop" => Stop,
}

/// The arguments of a tool, read and checked by its declaration. The payload of a `send`
/// is not among them.
///
/// # Errors
/// The refusal, as every agent's entry words it.
pub fn read<T: Tool>(arguments: &Map<String, Value>) -> Result<T, Value> {
    let verb = T::declared();
    let given: Map<String, Value> = arguments
        .iter()
        .filter(|(k, _)| *k != "payload")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let read = validate(verb.name, verb.schema(), &Value::Object(given))?;
    serde_json::from_value(read).map_err(|e| unparsed(verb.name, &e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().expect("an object").clone()
    }

    #[test]
    fn routing_given_as_text_is_read_as_declared() {
        let r: Send = read(&args(json!({
            "target_id": "007", "timeout": "2.5", "retries": "3", "id": "12", "re": "41",
            "title": "7", "payload": {"type": "read", "limit": "20"},
        })))
        .unwrap();
        assert_eq!(r.target_id.as_deref(), Some("007"));
        assert_eq!((r.timeout, r.retries), (Some(2.5), Some(3)));
        assert_eq!(r.id, Some(IdOrName::from("12")));
        assert_eq!(r.re, Some(IdOrName::from("41")));
        assert_eq!(r.title.as_deref(), Some("7"));
    }

    #[test]
    fn a_wrong_routing_value_is_refused_by_its_name() {
        for (field, given) in [
            ("timeout", json!("soon")),
            ("retries", json!("-1")),
            ("retries", json!(1.5)),
            ("id", json!([1])),
            ("title", json!({"a": 1})),
        ] {
            let r = read::<Send>(&args(json!({"target_id": "a", field: given.clone()})))
                .expect_err("refused");
            assert_eq!(r["reason"], "bad_arg", "{given}: {r}");
            assert_eq!(r["arg"], field, "{given}: {r}");
            assert_eq!(r["verb"], "send", "{given}: {r}");
        }
    }

    #[test]
    fn an_integer_argument_is_read_by_the_same_parser() {
        for given in [json!("3"), json!(3), json!(" 3 ")] {
            let k: Keep = read(&args(json!({"of": given, "summary": "x"}))).unwrap();
            assert_eq!(k.of, 3);
        }
        for bad in ["+5", "03", "", "x", "٣"] {
            let r = read::<Keep>(&args(json!({"of": bad, "summary": "x"}))).expect_err("refused");
            assert_eq!(r["arg"], "of", "{bad:?}: {r}");
        }
        let r = read::<Keep>(&args(json!({"summary": "x"}))).expect_err("refused");
        assert_eq!(
            (&r["reason"], &r["arg"]),
            (&json!("missing_arg"), &json!("of"))
        );
    }
}
