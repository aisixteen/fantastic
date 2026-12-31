//! THE CONVERSATION, READ: the questions the script asked, the chat's replies to them and what a
//! person wrote, from the messages of one request, since the setup began. The script keeps
//! nothing between two answers: the draft rides in the `request_id` of its last question.

use fantastic_ai::grammar::Grammar;
use fantastic_ai::route::header;
use fantastic_ai::tool_parse;
use serde_json::{Map, Value};

/// One entry of the conversation.
#[derive(Debug, Clone)]
pub(crate) enum Item {
    /// The chat's notice that its setup begins ([`fantastic_ai::setup::opening`]).
    Start,
    /// An answer of the script: the arguments of the call it made, or a text.
    Own(Vec<Map<String, Value>>),
    Told,
    /// The reply to a call of the chat.
    Reply {
        verb: String,
        body: Value,
    },
    /// A message of a person or of another agent; `re`: the question it answers.
    Said {
        re: Option<i64>,
        text: String,
    },
}

/// The conversation of a request since its setup began, oldest first; the system block is left
/// out. What a model wrote before is none of the script's.
pub(crate) fn items(messages: &[Value]) -> Vec<Item> {
    let g = Grammar::shipped();
    let mut out = Vec::new();
    for m in messages {
        let text = m["content"].as_str().unwrap_or("");
        match m["role"].as_str() {
            Some("assistant") => {
                let calls = tool_parse::calls_of(g, text);
                out.push(if calls.is_empty() {
                    Item::Told
                } else {
                    Item::Own(calls.into_iter().map(|c| c.arguments).collect())
                });
            }
            Some("user") => out.extend(header::blocks(g, text).into_iter().map(|b| item(g, b))),
            _ => {}
        }
    }
    let begins = out.iter().rposition(|i| matches!(i, Item::Start));
    out.split_off(begins.map_or(out.len(), |i| i + 1))
}

fn item(g: &Grammar, block: &str) -> Item {
    if let Some(tag) = header::reply(g, block) {
        let body = parsed(block[tag.end..].trim());
        return Item::Reply {
            verb: tag.verb,
            body,
        };
    }
    let from = header::vouched(g, block);
    if from.is_none() && block.trim() == fantastic_ai::setup::opening() {
        return Item::Start;
    }
    let (re, from) = from.map_or((None, 0), |v| (v.re, v.end));
    Item::Said {
        re,
        text: block[from..].trim().to_string(),
    }
}

/// A reply's body: its JSON, which a refusal has a line of words over.
fn parsed(body: &str) -> Value {
    let json = |s: &str| serde_json::from_str(s).ok();
    json(body)
        .or_else(|| json(body.split_once('\n')?.1.trim()))
        .unwrap_or_else(|| Value::String(body.to_string()))
}
