//! THE SAME ANSWER AGAIN AND AGAIN (#1363): the repeat check from one answer to the next.
//!
//! A chat whose record checks its model (`repeat_check`) is told when its last [`ANSWERS`]
//! answers all say one same sentence and make the same calls, and the replies in between never
//! changed (owner, 2026-12-25: after five, and the chat goes on). A reply that changed is
//! progress, and so is anything else that came: a message, an error, a report. An agent that
//! waits for a job may ask the same a few times and be right.
//!
//! Read from the chat's stored rows, so a restart changes nothing and no state is kept. The note is
//! a row beside a reply, so what came after that answer is not what came before it: the count
//! starts again, and an answer that goes on the same is told again [`ANSWERS`] answers later.

use serde_json::{Map, Value};

use crate::dialect::What;
use crate::grammar::Grammar;
use crate::row::Row;

/// The answers in a row that say and do the same before the model is told.
pub(crate) const ANSWERS: usize = 5;

/// The longest piece of the sentence the note names (characters).
const NAMED: usize = 200;

/// What an answer says and does.
struct Answer {
    said: Vec<String>,
    calls: Vec<(String, Map<String, Value>)>,
}

impl Answer {
    /// `text` as it is stored: in the default call form.
    fn read(text: &str) -> Self {
        let d = crate::dialect::by_id(crate::dialect::DEFAULT_ID);
        let prose: Vec<&str> = d
            .read(text)
            .into_iter()
            .filter(|p| p.what == What::Text)
            .map(|p| &text[p.start..p.end])
            .collect();
        let calls = crate::tool_parse::calls_of(Grammar::shipped(), text);
        Self {
            said: crate::repeat_check::said(&prose.join("\n"))
                .into_iter()
                .map(str::to_string)
                .collect(),
            calls: calls.into_iter().map(|c| (c.name, c.arguments)).collect(),
        }
    }
}

/// The replies in the row `text`, each what it answers (the agent, the verb, the title) and its
/// body: what names this one delivery (its number, its place in a batch) is left out. `None`
/// when the row holds anything but replies.
fn replies(text: &str) -> Option<Vec<String>> {
    let g = Grammar::shipped();
    crate::route::header::blocks(g, text)
        .into_iter()
        .map(|b| {
            let t = crate::route::header::reply(g, b)?;
            let title = t.title.unwrap_or_default();
            Some(format!("{} {} {title}\n{}", t.target, t.verb, &b[t.end..]))
        })
        .collect()
}

/// The sentence the answer `text` and the [`ANSWERS`]` - 1` before it in `rows` all say, when they
/// also make the same calls and got the same replies: the longest one. `rows` is the
/// conversation the answer was asked over, in order, what came last included.
pub(crate) fn said_again(rows: &[Row], text: &str) -> Option<String> {
    let d = crate::dialect::by_id(crate::dialect::DEFAULT_ID);
    let now = Answer::read(&crate::model_format::read::answer_of(d, text));
    let mut same = now.said;
    if same.is_empty() || now.calls.is_empty() {
        return None;
    }
    let field = |r: &Row, key: &str| {
        r.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    // what came after the answer being looked for, and after the one looked at before it
    let (mut came, mut after): (Vec<String>, Option<Vec<String>>) = (Vec::new(), None);
    let mut before = 0;
    for r in rows.iter().rev() {
        // a wrong answer and the note that asked again: the pass's own, no answer taken
        if field(r, "kind") == "attempt" {
            continue;
        }
        let content = field(r, "content");
        if field(r, "role") != "assistant" {
            came.extend(replies(&content)?);
            continue;
        }
        // replies come in any order
        came.sort_unstable();
        if came.is_empty() || after.as_ref().is_some_and(|a| *a != came) {
            return None;
        }
        after = Some(std::mem::take(&mut came));
        let one = Answer::read(&content);
        same.retain(|s| one.said.contains(s));
        if same.is_empty() || one.calls != now.calls {
            return None;
        }
        before += 1;
        if before == ANSWERS - 1 {
            let said = same.into_iter().max_by_key(|s| s.chars().count())?;
            let cut = said.char_indices().nth(NAMED).map(|(i, _)| i);
            return Some(cut.map_or_else(|| said.clone(), |i| format!("{}…", &said[..i])));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAY: &str = "I'll check whether the build is ready.";

    fn call(path: &str) -> String {
        crate::dialect::written::send(
            crate::dialect::DEFAULT_ID,
            "files",
            json!({"type": "read", "path": path}),
        )
    }

    fn answer(say: &str, path: &str) -> String {
        format!("{say}\n{}", call(path))
    }

    fn reply(pid: usize, body: &str) -> String {
        format!("[reply to {pid} · files read]\n{body}")
    }

    /// Four answers, each with its reply, then `last`: what is said again.
    fn told(change: impl Fn(usize, &mut String, &mut String), last: &str) -> Option<String> {
        let rows: Vec<Row> = (0..4)
            .flat_map(|i| {
                let (mut a, mut r) = (answer(SAY, "a.md"), reply(40 + i, "not yet"));
                change(i, &mut a, &mut r);
                [
                    json!({"role": "assistant", "content": a}),
                    json!({"role": "user", "content": r}),
                ]
            })
            .map(Row::from)
            .collect();
        said_again(&rows, last)
    }

    /// Five answers with one same sentence, the same call and the same reply are told; what else
    /// they say may differ.
    #[test]
    fn the_fifth_same_answer_is_told() {
        let last = answer(SAY, "a.md");
        assert_eq!(told(|_, _, _| {}, &last).as_deref(), Some(SAY));
        let more = told(
            |i, a, _| *a = answer(&format!("Try number {i}. {SAY}"), "a.md"),
            &answer(&format!("Once more. {SAY}"), "a.md"),
        );
        assert_eq!(more.as_deref(), Some(SAY));
        let rows = [
            json!({"role": "assistant", "content": last}),
            json!({"role": "user", "content": reply(1, "not yet")}),
        ];
        let three: Vec<Row> = (0..3).flat_map(|_| rows.clone()).map(Row::from).collect();
        assert_eq!(said_again(&three, &last), None, "the fourth is not");
    }

    /// Another call, another sentence, a reply that changed, a message in between: progress.
    #[test]
    fn what_changed_is_progress() {
        let last = answer(SAY, "a.md");
        for i in 0..4 {
            let at = |f: fn(&mut String, &mut String)| {
                told(
                    |n, a, r| {
                        if n == i {
                            f(a, r)
                        }
                    },
                    &last,
                )
            };
            assert_eq!(at(|a, _| *a = answer(SAY, "b.md")), None, "call {i}");
            assert_eq!(
                at(|a, _| *a = answer("Now I look.", "a.md")),
                None,
                "say {i}"
            );
            assert_eq!(at(|_, r| *r = reply(9, "ready")), None, "reply {i}");
            assert_eq!(at(|_, r| *r = "Go on.".to_string()), None, "message {i}");
            assert_eq!(
                at(|_, r| r.push_str("\n\n[reply to - · - -]\na note")),
                None,
                "note {i}"
            );
        }
        assert_eq!(told(|_, _, _| {}, &answer(SAY, "b.md")), None);
        assert_eq!(told(|_, _, _| {}, &answer("Now I look.", "a.md")), None);
    }

    /// Calls with no word said, and words with no call, are not this check's.
    #[test]
    fn it_takes_a_sentence_and_a_call() {
        assert_eq!(told(|_, a, _| *a = call("a.md"), &call("a.md")), None);
        assert_eq!(told(|_, a, _| *a = SAY.to_string(), SAY), None);
    }

    /// A wrong answer that was asked again is no answer taken; a long sentence is named by its start.
    #[test]
    fn attempts_are_passed_over_and_a_long_sentence_is_named_by_its_start() {
        let long = format!("I'll check {}.", "again and ".repeat(40));
        let last = answer(&long, "a.md");
        let rows: Vec<Row> = (0..4)
            .flat_map(|i| {
                [
                    json!({"role": "assistant", "kind": "attempt", "content": "broken"}),
                    json!({"role": "user", "kind": "attempt", "content": "Write the call."}),
                    json!({"role": "assistant", "content": last}),
                    json!({"role": "user", "content": reply(i, "x")}),
                ]
            })
            .map(Row::from)
            .collect();
        let said = said_again(&rows, &last).expect("told");
        assert_eq!(said.chars().count(), NAMED + 1);
        assert!(said.ends_with('…') && long.starts_with(said.trim_end_matches('…')));
    }
}
