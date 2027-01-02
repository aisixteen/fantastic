//! THE SCRIPT: the next answer of a chat in setup, from its conversation ([`next`]).
//!
//! An answer is a question (the chat's `inquiry` to itself) or a text. What it needs from other
//! agents it asks for as the setup backend, one call at a time ([`Act::Call`]): the replies got
//! for this answer are its memory, by title ([`Run::want`]), and the step runs again with each.
//! Nothing is waited for, and nothing is kept between two answers.
//!
//! IT READS BEFORE IT CHANGES: what exists is read each time a setup begins, and again when a
//! person picks what to change, so it does not matter who made or changed the chat.

use fantastic_ai::dialect::Call;
use fantastic_ai::grammar::Grammar;
use fantastic_ai::tool_parse::render_call;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::draft::{Draft, Field, Old};
use crate::read::{items, Item};
use crate::TEXTS;

/// How many models a question shows as buttons.
const SHOWN: usize = 20;
/// How many of the chat's last messages are read for a failure.
const LAST: usize = 10;
/// How much of an error is shown.
const WHY: usize = 400;
/// The settings a person may set here: each one's field; the last is the chat's.
const SETTINGS: [&str; 4] = ["effort", "temperature", "max_tokens", "context_window"];
const EFFORTS: [&str; 4] = ["low", "medium", "high", "max"];
/// The field of a key in a credential store.
const API_KEY: &str = "api_key";

/// A provider that is there, whoever made it.
#[derive(Clone, Debug, Default)]
pub(crate) struct There {
    pub id: String,
    /// Its bundle's name.
    pub name: String,
    pub model: String,
    pub credentials: Value,
    /// The other chats that run on it.
    pub serves: Vec<String>,
    /// The chat may call it, and so may this backend, and its record has what its bundle requires.
    pub open: bool,
}

/// A key store a new key may go to, and where it keeps one (its record's `backend`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Store {
    pub id: String,
    pub backend: String,
}

/// An entry of a key store: the store, and the entry's name.
type Entry = (String, String);

impl Cfg {
    /// The entry a provider's record names, when it is one made here.
    pub fn entry_of(&self, set: &Map<String, Value>) -> Option<Entry> {
        let c = set.get("credentials")?;
        let (store, entry) = (shown(&c["store"]), shown(&c["ref"]));
        let ours = entry.starts_with(&self.entry);
        (ours && self.stores.iter().any(|s| s.id == store)).then_some((store, entry))
    }
}

/// The entry a key of `chat` takes in a key store. The stores are the person's, not the project's:
/// it carries the start of the project's own id (`guid`), so a chat of the same name in another
/// project never takes or removes it.
pub(crate) fn entry_name(chat: &str, guid: &str) -> String {
    let project: String = guid.chars().take(8).collect();
    format!("{chat}_key_{project}")
}

/// Who the script works for and on: its record, and where it runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cfg {
    /// The setup backend.
    pub me: String,
    /// The chat it answers and sets up.
    pub chat: String,
    /// The provider bundles its record's `create` line names.
    pub makes: Vec<String>,
    /// The providers that are there, read for each answer.
    pub there: Vec<There>,
    /// What a new key's entry begins with ([`entry_name`]).
    pub entry: String,
    /// The key stores a new key may go to; the first is the one its record names.
    pub stores: Vec<Store>,
    pub rest: Option<String>,
    /// This backend may put up an MCP agent, and this program holds its bundle.
    pub exposes: bool,
    /// The MCP agent its record names, there or not.
    pub mcp: Option<String>,
    /// That agent is there now.
    pub up: bool,
    /// Another chat is in setup too: the MCP agent serves both.
    pub shared: bool,
    /// The program as an AI agent starts it: its whole path.
    pub exe: String,
    /// The web host the address leg belongs to.
    pub web: Option<String>,
    /// The program a terminal calls, and the state folder it names.
    pub program: String,
    pub state: String,
}

/// A call for another agent, and the title its reply is known by.
pub(crate) struct Wanted {
    pub target: String,
    pub title: String,
    pub payload: Value,
}

/// The replies got for one answer, by the title of their call.
pub(crate) type Got = Vec<(String, Value)>;

/// The next step of an answer.
pub(crate) enum Next {
    /// This call first: its reply is added to what was got, and the answer is asked for again.
    Call(Wanted),
    /// The answer, as the chat stores it.
    Text(String),
}

/// One answer, or the call it needs first.
enum Act {
    Say(String),
    Call(Wanted),
    Ask {
        at: String,
        draft: Box<Draft>,
        text: String,
        options: Vec<String>,
        help: String,
    },
}

/// The tag of a question.
#[derive(serde::Serialize, Deserialize)]
struct Tag {
    at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    help: String,
    #[serde(default)]
    draft: Draft,
}

/// The last question and what came after it.
struct Asked<'a> {
    tag: Tag,
    options: Vec<String>,
    after: &'a [Item],
    /// The question's number, once it is known.
    re: Option<i64>,
}

type Step<T> = Result<T, Box<Act>>;

fn t(key: &str) -> String {
    TEXTS.text(key).to_string()
}

fn say(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// A text that holds JSON as it stands: each `{name}` is filled, every other brace is its own.
pub(crate) fn filled(key: &str, params: &[(&str, &str)]) -> String {
    let fill = |text: String, (name, v): &(&str, &str)| text.replace(&format!("{{{name}}}"), v);
    params.iter().fold(t(key), fill)
}

/// THE NEXT ANSWER to `messages`, or the call it needs beside the replies it `got`.
pub(crate) fn next(messages: &[Value], got: &Got, cfg: &Cfg) -> Next {
    match decide(&items(messages), got, cfg) {
        Act::Call(c) => Next::Call(c),
        act => Next::Text(write(act, cfg)),
    }
}

fn write(act: Act, cfg: &Cfg) -> String {
    match act {
        Act::Say(text) => text,
        Act::Call(c) => send(&c.target, &c.title, c.payload),
        Act::Ask {
            at,
            draft,
            text,
            options,
            help,
        } => {
            let tag = json!(Tag {
                at,
                help,
                draft: *draft,
            })
            .to_string();
            let mut payload = json!({"type": "inquiry", "text": text, "kind": "text",
                                     "request_id": tag, "reply_client_id": cfg.chat});
            if !options.is_empty() {
                payload["kind"] = json!("single");
                payload["options"] = json!(options);
            }
            send(&cfg.chat, &text, payload)
        }
    }
}

fn send(target: &str, title: &str, payload: Value) -> String {
    let g = Grammar::shipped();
    let mut args = Map::new();
    args.insert(
        g.key("routing").to_string(),
        json!({g.route("target_id"): target, g.route("title"): title}),
    );
    if let Value::Object(p) = payload {
        args.extend(p);
    }
    let call = Call {
        name: g.tool("send").to_string(),
        arguments: Value::Object(args),
    };
    render_call(g, &call)
}

/// The script's question in an own answer: its tag and its options.
fn question(item: &Item) -> Option<(Tag, Vec<String>)> {
    let Item::Own(calls) = item else { return None };
    calls.iter().find_map(|c| {
        let p = c.get("payload")?;
        (p["type"] == "inquiry").then_some(())?;
        let tag = serde_json::from_str(p["request_id"].as_str()?).ok()?;
        let options = p["options"].as_array().into_iter().flatten();
        Some((
            tag,
            options
                .filter_map(|o| Some(o.as_str()?.to_string()))
                .collect(),
        ))
    })
}

/// The last question and the entries after it; `None` without one, or once its answer was
/// answered with a text: what it asked for is done then.
fn place(items: &[Item]) -> Option<Asked<'_>> {
    let (i, (tag, options)) = items
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, it)| question(it).map(|q| (i, q)))?;
    let after = &items[i + 1..];
    let re = number(&items[..i], after);
    let answered = after
        .iter()
        .position(|i| matches!(i, Item::Said { re: Some(r), .. } if Some(*r) == re));
    let done = |at: usize| after[at..].iter().any(|i| matches!(i, Item::Told));
    (!answered.is_some_and(done)).then_some(Asked {
        tag,
        options,
        after,
        re,
    })
}

/// The number of the question that stands between `before` and `after`: from the chat's reply to
/// it, or from an answer that came before that reply. A number known before the question is an
/// older one's, whose reply may come this late.
fn number(before: &[Item], after: &[Item]) -> Option<i64> {
    let answers = |i: &Item| match i {
        Item::Said { re, .. } => *re,
        _ => None,
    };
    let old = |re: &i64| {
        before
            .iter()
            .any(|i| question_re(i) == Some(*re) || answers(i) == Some(*re))
    };
    let first =
        |of: &dyn Fn(&Item) -> Option<i64>| after.iter().find_map(|i| of(i).filter(|re| !old(re)));
    first(&question_re).or_else(|| first(&answers))
}

/// The number of a question, from the chat's reply to it.
fn question_re(item: &Item) -> Option<i64> {
    match item {
        Item::Reply { verb, body, .. } if verb == "inquiry" => body["re"].as_i64(),
        _ => None,
    }
}

fn decide(items: &[Item], got: &Got, cfg: &Cfg) -> Act {
    let run = Run { cfg, got };
    let Some(q) = place(items) else {
        return run.enter("").unwrap_or_else(|act| *act);
    };
    let re = q.re;
    let answer = q
        .after
        .iter()
        .position(|i| matches!(i, Item::Said { re: Some(r), .. } if Some(*r) == re));
    let Some(at) = answer else {
        let said = q.after.iter().rev().find_map(|i| match i {
            Item::Said { re, .. } => Some(*re),
            _ => None,
        });
        return Act::Say(match said {
            // an answer to an earlier question
            Some(Some(_)) => t("over"),
            Some(None) => t("below"),
            None if q.tag.help.is_empty() => t("below"),
            None => q.tag.help,
        });
    };
    let Item::Said { text, .. } = &q.after[at] else {
        return Act::Say(t("below"));
    };
    let picked = pick(text, &q.options);
    run.answer(&q.tag, &q.options, picked, text)
        .unwrap_or_else(|act| *act)
}

/// The option an answer names: its number, or its text.
fn pick(answer: &str, options: &[String]) -> Option<String> {
    let answer = answer.trim();
    let by_number = answer.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    let by_text = || options.iter().find(|o| o.eq_ignore_ascii_case(answer));
    by_number
        .and_then(|n| options.get(n))
        .or_else(by_text)
        .cloned()
}

/// What a bundle is called here, and its usual address.
#[derive(Deserialize)]
struct Known {
    name: String,
    label: String,
    #[serde(default)]
    endpoint: Option<String>,
}

/// Whether bundle `name` is a provider of the list.
pub(crate) fn listed(name: &str) -> bool {
    known().iter().any(|k| k.name == name)
}

fn known() -> Vec<Known> {
    serde_json::from_str(include_str!("res/providers.json")).unwrap_or_default()
}

/// The name of the bundle a record's module names.
pub(crate) fn bundle_name(module: &str) -> &str {
    module.strip_suffix(".tools").unwrap_or(module)
}

/// The name a person reads for bundle `name`: its own where the list has none.
fn label(name: &str) -> String {
    known()
        .into_iter()
        .find(|k| k.name == name)
        .map_or_else(|| name.to_string(), |k| k.label)
}

/// A value on one line.
fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(list) => list.iter().map(shown).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

/// Why a reply is a refusal, short enough to read; `None`: it is none.
fn why(body: &Value) -> Option<String> {
    let e = body.get("error").filter(|e| !e.is_null())?;
    let text = shown(e);
    let cut: String = text.chars().take(WHY).collect();
    Some(if cut.len() < text.len() {
        format!("{cut}…")
    } else {
        cut
    })
}

/// The `host[:port]` of an address, as a key's entry keeps it.
fn host(address: &str) -> String {
    let rest = address.split_once("://").map_or(address, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host.rsplit('@').next().unwrap_or("").to_lowercase()
}

/// What exists now.
struct Seen {
    chat: Map<String, Value>,
    provider: Option<Old>,
    failed: Option<String>,
}

/// One answer in the making.
struct Run<'a> {
    cfg: &'a Cfg,
    got: &'a Got,
}

impl Run<'_> {
    /// The reply to the call titled `title`; the call itself when it was not made yet.
    fn want(&self, title: &str, target: &str, payload: Value) -> Step<&Value> {
        match self.got.iter().rev().find(|(t, _)| t == title) {
            Some((_, body)) => Ok(body),
            None => Err(Box::new(Act::Call(Wanted {
                target: target.to_string(),
                title: title.to_string(),
                payload,
            }))),
        }
    }

    fn ask(&self, at: &str, draft: Draft, text: String, options: Vec<String>, help: String) -> Act {
        Act::Ask {
            at: at.to_string(),
            draft: Box::new(draft),
            text,
            options,
            help,
        }
    }

    // ── what exists ─────────────────────────────────────────────────────

    /// What the chat runs on.
    fn look(&self) -> Step<Seen> {
        let chat = &self.cfg.chat;
        let read = json!({"type": "reflect", "tree": "none"});
        let c = self.want(&say("title.chat", &[("chat", chat)]), chat, read)?;
        let mut on = Map::new();
        for k in ["provider_id", "model", "context_window"] {
            if let Some(v) = c.get(k).filter(|v| !v.is_null()) {
                on.insert(k.to_string(), v.clone());
            }
        }
        let provider = match c["provider_id"].as_str().filter(|id| !id.is_empty()) {
            Some(id) if self.there(id)? => self.provider(id, on.get("model"))?,
            _ => None,
        };
        let failed = if provider.is_some() {
            self.last_failure()?
        } else {
            None
        };
        Ok(Seen {
            chat: on,
            provider,
            failed,
        })
    }

    /// Whether agent `id` is there. Known from the list: no call to one that is not is refused.
    fn there(&self, id: &str) -> Step<bool> {
        let read = json!({"type": "reflect", "tree": "ids"});
        Ok(among(self.want(&t("title.ids"), "kernel", read)?, id))
    }

    /// Provider `id` as its record has it; `model`: the chat's, the one it runs. `None`: it does
    /// not say what it is.
    fn provider(&self, id: &str, model: Option<&Value>) -> Step<Option<Old>> {
        let read = json!({"type": "reflect", "tree": "none"});
        let p = self.want(&say("title.provider", &[("provider", id)]), id, read)?;
        if why(p).is_some() {
            return Ok(None);
        }
        let mut set = Map::new();
        for k in [
            "endpoint",
            "command",
            "tokenizer",
            "model",
            "credentials",
            "effort",
            "temperature",
            "max_tokens",
        ] {
            if let Some(v) = p.get(k).filter(|v| !v.is_null()) {
                // some backends say that they ignore the effort, in words
                if k != "effort" || EFFORTS.contains(&v.as_str().unwrap_or("")) {
                    set.insert(k.to_string(), v.clone());
                }
            }
        }
        if let Some(m) = model {
            set.insert("model".into(), m.clone());
        }
        let parent = &p["parent_id"];
        Ok(Some(Old {
            provider: id.to_string(),
            name: bundle(p),
            set,
            ours: *parent == self.cfg.me.as_str() || *parent == self.cfg.chat.as_str(),
            worked: true,
        }))
    }

    /// Why the chat's last request failed, when nothing worked since.
    fn last_failure(&self) -> Step<Option<String>> {
        let ask = json!({"type": "history", "limit": LAST});
        let last = self.want(&t("title.last"), &self.cfg.chat, ask)?;
        let rows = last["rows"].as_array().into_iter().flatten().rev();
        let ended = |r: &&Value| r["kind"] == "error" || r["role"] == "assistant";
        let row = rows
            .into_iter()
            .find(ended)
            .filter(|r| r["kind"] == "error");
        Ok(row.map(|r| {
            let text = ["head", "content", "text"]
                .iter()
                .find_map(|k| r[*k].as_str());
            text.unwrap_or("").to_string()
        }))
    }

    /// The draft of what exists.
    fn draft_of(seen: &Seen) -> Draft {
        let Some(old) = &seen.provider else {
            return Draft {
                chat: seen.chat.clone(),
                ..Draft::default()
            };
        };
        let key = old.set.contains_key("credentials");
        Draft {
            name: old.name.clone(),
            keyed: old.set.contains_key("endpoint").then_some(key),
            key: Some(key),
            saved: true,
            settled: true,
            set: old.set.clone(),
            now: old.set.clone(),
            provider: Some(old.provider.clone()),
            chat: seen.chat.clone(),
            old: Some(old.clone()),
            ..Draft::default()
        }
    }

    /// A person comes, or comes back.
    fn enter(&self, note: &str) -> Step<Act> {
        let seen = self.look()?;
        let draft = Self::draft_of(&seen);
        let Some(old) = &seen.provider else {
            return self.who(draft, note);
        };
        let key = if seen.failed.is_some() {
            "back.repair"
        } else {
            "back"
        };
        let text = self.ran(key, &old.name, draft.text("model"));
        let help = say("back.help", &[("now", &self.lines(&draft).join(", "))]);
        let (first, text) = match &seen.failed {
            Some(f) => (
                cause("", f),
                format!("{}\n{text}", say("back.failed", &[("why", f)])),
            ),
            None => ("", text),
        };
        let mut options = parts(&draft, first);
        options.push(t("part.test"));
        // a chat that works may have been brought here by mistake: the way out is first
        let at = if first.is_empty() { 0 } else { options.len() };
        options.insert(at, t("part.leave"));
        Ok(self.ask("back", draft, noted(note, text), options, help))
    }

    fn who(&self, draft: Draft, note: &str) -> Step<Act> {
        if self.cfg.rest.is_none() && !self.cfg.exposes {
            return self.kinds(draft, note);
        }
        let text = noted(note, say("who", &[("chat", &self.cfg.chat)]));
        let mut options = Vec::new();
        if self.cfg.rest.is_some() {
            options.push(t("who.agent"));
        }
        if self.cfg.exposes {
            options.push(t("who.mcp"));
        }
        options.push(t("who.me"));
        Ok(self.ask("who", draft, text, options, t("who.help")))
    }

    // ── the answers ─────────────────────────────────────────────────────

    fn answer(
        &self,
        tag: &Tag,
        options: &[String],
        picked: Option<String>,
        typed: &str,
    ) -> Step<Act> {
        let d = tag.draft.clone();
        let is = |key: &str| picked.as_deref() == Some(TEXTS.text(key));
        let invalid = || say("invalid", &[("answer", &short(typed))]);
        let again = |note: String| {
            Ok(self.ask(
                &tag.at,
                tag.draft.clone(),
                noted(&note, self.asked_text(tag)),
                options.to_vec(),
                tag.help.clone(),
            ))
        };
        match tag.at.as_str() {
            "who" if is("who.agent") => self.by_agent(d, ""),
            "who" if is("who.mcp") => self.by_mcp(d, ""),
            "who" | "agent" | "mcp" if is("who.me") => {
                self.unexpose()?;
                self.begin()
            }
            at @ ("agent" | "mcp") if is("agent.check") => {
                // the agent made the provider; the chat is put on it here, once it answers
                let mut seen = self.look()?;
                if seen.provider.is_none() && self.there(&self.provider_id())? {
                    seen.provider = self.provider(&self.provider_id(), None)?;
                }
                if seen.provider.is_none() {
                    let id = self.provider_id();
                    let note = say("agent.not_yet", &[("provider", &id)]);
                    return if at == "mcp" {
                        self.by_mcp(d, &note)
                    } else {
                        self.by_agent(d, &note)
                    };
                }
                self.apply(Self::draft_of(&seen))
            }
            "kind" => match picked {
                Some(p) => self.kind(d, &p),
                None => again(invalid()),
            },
            "keyed" if is("keyed.no") => self.go_on(
                Draft {
                    key: Some(false),
                    ..d
                },
                "",
            ),
            "keyed" if is("keyed.yes") => self.go_on(
                Draft {
                    key: Some(true),
                    ..d
                },
                "",
            ),
            "store" => match self
                .stores()
                .into_iter()
                .find(|(o, _)| Some(o) == picked.as_ref())
            {
                Some((_, id)) => self.go_on(
                    Draft {
                        store: Some(id),
                        ..d
                    },
                    "",
                ),
                None => again(invalid()),
            },
            "key" if is("key.saved") => self.go_on(Draft { saved: true, ..d }, ""),
            "key" => again(t("key.typed")),
            "model" if is("model.list") => self.models(d),
            "model" | "pick" => {
                let m = picked.unwrap_or_else(|| typed.trim().to_string());
                if m.is_empty() {
                    return again(invalid());
                }
                self.go_on(with(d, "model", json!(m)), "")
            }
            "settings" => match SETTINGS.iter().find(|s| is(&format!("settings.{s}"))) {
                _ if is("settings.keep") => self.go_on(Draft { settled: true, ..d }, ""),
                Some(s) => Ok(self.setting(d, s, "")),
                None => again(invalid()),
            },
            "sum" if is("sum.apply") => self.apply(d),
            "sum" if is("sum.change") => {
                let options = parts(&d, "");
                Ok(self.ask("change", d, t("change"), options, t("change.help")))
            }
            "back" if is("part.leave") => Ok(Act::Say(say("left", &[("chat", &self.cfg.chat)]))),
            "back" if picked.is_some() => {
                // the question may have stood for days: what exists is read again
                let seen = self.look()?;
                if seen.provider.is_none() {
                    return self.enter("");
                }
                self.part(Self::draft_of(&seen), &picked.unwrap_or_default())
            }
            "change" | "fail" if picked.is_some() => self.part(d, &picked.unwrap_or_default()),
            at => {
                if let Some(f) = at.strip_prefix("field:") {
                    return self.field_answer(d, f, picked, typed, again);
                }
                if let Some(s) = at.strip_prefix("set:") {
                    return Ok(self.setting_answer(d, s, picked, typed));
                }
                again(invalid())
            }
        }
    }

    /// The text of the question `tag` asked.
    fn asked_text(&self, tag: &Tag) -> String {
        match tag.at.as_str() {
            "who" => say("who", &[("chat", &self.cfg.chat)]),
            "back" => self.ran("back", &tag.draft.name, tag.draft.text("model")),
            "sum" => self.sum_text(&tag.draft),
            "pick" => t("model.pick"),
            at => match at.split_once(':') {
                Some(("field", "endpoint")) => t("field.endpoint"),
                Some(("field", f)) => say("field.other", &[("name", f)]),
                Some(("set", s)) => t(&format!("set.{s}")),
                _ => t(at),
            },
        }
    }

    /// `I do it here`: what exists is read again, so a set-up made meanwhile is not made twice.
    fn begin(&self) -> Step<Act> {
        let seen = self.look()?;
        if seen.provider.is_some() {
            return self.enter("");
        }
        self.kinds(Self::draft_of(&seen), "")
    }

    fn by_agent(&self, draft: Draft, note: &str) -> Step<Act> {
        let (Some(rest), Some(web)) = (&self.cfg.rest, &self.cfg.web) else {
            return self.kinds(draft, note);
        };
        let host = self.want(
            &t("title.web"),
            web,
            json!({"type": "reflect", "tree": "none"}),
        )?;
        let port = shown(&host["port"]);
        let chat = &self.cfg.chat;
        let text = filled(
            "agent.text",
            &[
                ("url", &format!("http://127.0.0.1:{port}/{rest}")),
                ("chat", chat),
                ("provider", &self.provider_id()),
                ("setup", &self.cfg.me),
                ("store", self.store(&Draft::default())),
                ("entry", &self.cfg.entry),
            ],
        );
        let options = vec![t("agent.check"), t("who.me")];
        let help = say("agent.help", &[("text", &text)]);
        Ok(self.ask("agent", draft, noted(note, t("agent")), options, help))
    }

    /// `Expose MCP`: the one MCP agent is put up, unless it is there, and the person connects their
    /// AI agent to it. The record names it before it exists, so it is never taken for the
    /// everyday one.
    fn by_mcp(&self, draft: Draft, note: &str) -> Step<Act> {
        let name =
            |to: Value| json!({"type": "update_agent", "id": self.cfg.me, crate::mcp::FIELD: to});
        let there = match &self.cfg.mcp {
            Some(id) => self.there(id)?,
            None => false,
        };
        if !there {
            let first = format!("{}_mcp", self.cfg.me);
            let (mut id, mut n) = (first.clone(), 1);
            while self.there(&id)? {
                n += 1;
                id = format!("{first}_{n}");
            }
            let r = self.want(&t("title.name_mcp"), "kernel", name(json!(id)))?;
            if let Some(e) = why(r) {
                return self.who(draft, &say("mcp.failed", &[("why", &e)]));
            }
            let make = json!({"type": "create_agent", "parent_id": self.cfg.me,
                "handler_module": crate::mcp::BUNDLE, "id": id});
            let r = self.want(&t("title.make_mcp"), "kernel", make)?;
            // there all the same: another chat's setup made it in this moment, and it serves both
            if let Some(e) = why(r).filter(|_| !self.cfg.up) {
                self.want(&t("title.unname_mcp"), "kernel", name(Value::Null))?;
                return self.who(draft, &say("mcp.failed", &[("why", &e)]));
            }
        }
        let command = say(
            "mcp.command",
            &[("program", &self.cfg.exe), ("state", &self.cfg.state)],
        );
        let help = say(
            "mcp.help",
            &[("command", &command), ("chat", &self.cfg.chat)],
        );
        let options = vec![t("agent.check"), t("who.me")];
        Ok(self.ask("mcp", draft, noted(note, t("mcp")), options, help))
    }

    /// The person goes on here: the MCP agent goes, unless another chat is in setup too.
    fn unexpose(&self) -> Step<()> {
        let Some(id) = self.cfg.mcp.as_ref().filter(|_| !self.cfg.shared) else {
            return Ok(());
        };
        if self.there(id)? {
            let gone = json!({"type": "delete_agent", "id": id});
            self.want(&t("title.remove_mcp"), "kernel", gone)?;
        }
        let empty = json!({"type": "update_agent", "id": self.cfg.me, crate::mcp::FIELD: null});
        self.want(&t("title.unname_mcp"), "kernel", empty)?;
        Ok(())
    }

    fn provider_id(&self) -> String {
        format!("{}_provider", self.cfg.chat)
    }

    /// The command that saves the key under `entry` of `store`, without showing it.
    fn command(&self, (store, entry): &Entry) -> String {
        let item = json!({"target": store, "payload":
            {"type": "set", "ref": entry, "fields": {API_KEY: "$env:FANTASTIC_KEY"}}});
        say(
            "key.command",
            &[
                ("program", &self.cfg.program),
                ("state", &self.cfg.state),
                ("item", &item.to_string()),
            ],
        )
    }

    // ── the stages ──────────────────────────────────────────────────────

    /// The other chats that run on provider `id`.
    fn serves(&self, id: &str) -> &[String] {
        let p = self.cfg.there.iter().find(|p| p.id == id);
        p.map_or(&[], |p| p.serves.as_slice())
    }

    /// The providers that are there and the chat may be put on, as options: not the one it has.
    fn there_for(&self, d: &Draft) -> Vec<(String, &There)> {
        let mine = |id: &str| {
            d.provider.as_deref() == Some(id) || d.old.as_ref().is_some_and(|o| o.provider == id)
        };
        let open = self.cfg.there.iter().filter(|p| p.open && !mine(&p.id));
        let name = |p: &There| {
            let on = [label(&p.name), p.model.clone()];
            let on: Vec<String> = on.into_iter().filter(|s| !s.is_empty()).collect();
            say("kind.use", &[("id", &p.id), ("on", &on.join(", "))])
        };
        open.take(SHOWN).map(|p| (name(p), p)).collect()
    }

    /// The provider made for this draft and never applied goes: another takes its place.
    fn drop_unused(&self, d: &Draft) -> Step<()> {
        let old = d.old.as_ref().map(|o| &o.provider);
        let made = d
            .provider
            .as_ref()
            .filter(|p| d.picked.is_none() && Some(*p) != old);
        if let Some(id) = made.filter(|id| self.serves(id).is_empty()) {
            let gone = json!({"type": "delete_agent", "id": id});
            self.want(&t("title.remove_new"), "kernel", gone)?;
        }
        Ok(())
    }

    /// The chat is to run on provider `id`, which is there: only its model is left to pick.
    fn put_on(&self, d: Draft, id: &str) -> Step<Act> {
        self.drop_unused(&d)?;
        let Some(p) = self.provider(id, None)? else {
            return self.kinds(d, &say("agent.not_yet", &[("provider", id)]));
        };
        let key = p.set.contains_key("credentials");
        let on = Draft {
            name: p.name,
            keyed: p.set.contains_key("endpoint").then_some(key),
            key: Some(key),
            saved: true,
            settled: true,
            now: p.set.clone(),
            picked: Some(p.set.clone()),
            set: p.set,
            provider: Some(id.to_string()),
            window: d.window,
            chat: d.chat,
            old: d.old,
            ..Draft::default()
        };
        self.go_on(on, "")
    }

    /// Which provider: one that is there, or a new one of a bundle this backend's `create` line
    /// names and this program holds.
    fn kinds(&self, draft: Draft, note: &str) -> Step<Act> {
        let read = json!({"type": "reflect", "tree": "none", "bundles": "ids"});
        let r = self.want(&t("title.kinds"), &self.cfg.me, read)?;
        let names: Vec<&str> = r["bundles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|n| self.cfg.makes.iter().any(|m| m == n))
            .collect();
        let known = known();
        let first = known.iter().filter(|k| names.contains(&k.name.as_str()));
        let there = self.there_for(&draft);
        let help = if there.is_empty() {
            t("kind.help")
        } else {
            t("kind.help.there")
        };
        let mut options: Vec<String> = there.into_iter().map(|(name, _)| name).collect();
        options.extend(first.map(|k| k.label.clone()));
        let rest = names.iter().filter(|n| known.iter().all(|k| k.name != **n));
        options.extend(rest.map(|n| label(n)));
        Ok(self.ask("kind", draft, noted(note, t("kind")), options, help))
    }

    fn kind(&self, d: Draft, picked: &str) -> Step<Act> {
        let there = self
            .there_for(&d)
            .into_iter()
            .find(|(name, _)| name == picked);
        if let Some((_, p)) = there {
            return self.put_on(d, &p.id);
        }
        let name = known()
            .into_iter()
            .find(|k| k.label == picked)
            .map_or_else(|| picked.to_string(), |k| k.name);
        let read =
            json!({"type": "reflect", "tree": "none", "bundles": "all", "bundle_names": [name]});
        let title = say("title.fields", &[("name", picked)]);
        let r = self.want(&title, &self.cfg.me, read)?;
        let row = &r["bundles"][0];
        self.drop_unused(&d)?;
        let fields = || row["schema"]["fields"].as_array().into_iter().flatten();
        let ask = fields().filter(|f| {
            f["required"] == true && f["name"] != "memory_store_id" && f["name"] != "credentials"
        });
        let keyed = fields().find(|f| f["name"] == "credentials");
        let mut d = Draft {
            module: shown(&row["handler_module"]),
            ask: ask
                .filter_map(|f| serde_json::from_value::<Field>(f.clone()).ok())
                .collect(),
            keyed: keyed.map(|f| f["required"] == true),
            name,
            chat: d.chat,
            window: d.window,
            // the provider there is stays as it is until the new one works
            old: d.old,
            at: d.at,
            ..Draft::default()
        };
        if keyed.is_none() {
            d.key = Some(false);
        }
        self.go_on(d, "")
    }

    /// The first thing the draft still lacks, else the summary.
    fn go_on(&self, mut d: Draft, note: &str) -> Step<Act> {
        if let Some(f) = d.ask.iter().find(|f| !d.set.contains_key(&f.name)).cloned() {
            return Ok(self.field(d, &f, note));
        }
        if d.key.is_none() {
            if d.keyed != Some(true) {
                let options = vec![t("keyed.no"), t("keyed.yes")];
                return Ok(self.ask(
                    "keyed",
                    d,
                    noted(note, t("keyed")),
                    options,
                    t("keyed.help"),
                ));
            }
            d.key = Some(true);
        }
        if d.key == Some(false) {
            d.set.remove("credentials");
        } else if !d.saved {
            let stores = self.stores();
            if stores.len() > 1 && d.store.is_none() {
                let options = stores.into_iter().map(|(option, _)| option).collect();
                return Ok(self.ask(
                    "store",
                    d,
                    noted(note, t("store")),
                    options,
                    t("store.help"),
                ));
            }
            return self.key(d, note);
        }
        if d.text("model").is_empty() {
            return Ok(self.model(d, note));
        }
        if !d.settled {
            return Ok(self.settings(d, note));
        }
        let text = noted(note, self.sum_text(&d));
        let options = vec![t("sum.apply"), t("sum.change")];
        Ok(self.ask("sum", d, text, options, t("sum.help")))
    }

    fn field(&self, d: Draft, f: &Field, note: &str) -> Act {
        let at = format!("field:{}", f.name);
        if f.name == "endpoint" {
            let usual = known().into_iter().find(|k| k.name == d.name);
            let options = usual.and_then(|k| k.endpoint).into_iter().collect();
            let help = say("field.endpoint.help", &[("hint", &f.hint)]);
            return self.ask(&at, d, noted(note, t("field.endpoint")), options, help);
        }
        let text = say("field.other", &[("name", &f.name)]);
        let help = say("field.other.help", &[("hint", &f.hint)]);
        self.ask(&at, d, noted(note, text), choices(&f.ty), help)
    }

    fn field_answer(
        &self,
        d: Draft,
        name: &str,
        picked: Option<String>,
        typed: &str,
        again: impl Fn(String) -> Step<Act>,
    ) -> Step<Act> {
        let typed = typed.trim();
        let bad = || say("invalid", &[("answer", &short(typed))]);
        if name == "endpoint" {
            let v = picked.unwrap_or_else(|| typed.to_string());
            if !(v.starts_with("http://") || v.starts_with("https://")) || host(&v).is_empty() {
                return again(t("field.endpoint.bad"));
            }
            // a key's entry names its server: another server, another entry
            let saved = d.saved && host(d.text("endpoint")) == host(&v);
            return self.go_on(with(Draft { saved, ..d }, name, json!(v)), "");
        }
        let ty = d.ask.iter().find(|f| f.name == name).map_or("", |f| &f.ty);
        let value = match (picked, choices(ty).is_empty()) {
            (Some(p), _) => json!(p),
            (None, false) => return again(bad()),
            (None, true) if typed.is_empty() => return again(bad()),
            (None, true) => typed_as(ty, typed),
        };
        self.go_on(with(d, name, value), "")
    }

    /// The key stores, each as the option that names it.
    fn stores(&self) -> Vec<(String, String)> {
        let option = |s: &Store| {
            let kept = if s.backend == "keychain" {
                "store.keychain"
            } else {
                "store.file"
            };
            (say(kept, &[("id", &s.id)]), s.id.clone())
        };
        self.cfg.stores.iter().map(option).collect()
    }

    /// The key store of a draft: the one picked, else the one the record names.
    fn store<'a>(&'a self, d: &'a Draft) -> &'a str {
        let first = || self.cfg.stores.first().map_or("", |s| s.id.as_str());
        d.store.as_deref().unwrap_or_else(first)
    }

    /// The entry a new key takes in `store`. It is never the one the chat runs on: that one stays
    /// until the new one works.
    fn new_entry(&self, d: &Draft, store: &str) -> Entry {
        let first = (store.to_string(), self.cfg.entry.clone());
        let running = d.old.as_ref().and_then(|o| self.cfg.entry_of(&o.set));
        if running.as_ref() == Some(&first) {
            (first.0, format!("{}_2", first.1))
        } else {
            first
        }
    }

    /// The key: its entry is declared for the server's address, then the person saves it.
    fn key(&self, mut d: Draft, note: &str) -> Step<Act> {
        let store = self.store(&d).to_string();
        // the person changed their mind: the key saved in the other store does not stay there
        if let Some(at) = d.at.as_ref().filter(|at| **at != store) {
            let entry = self.new_entry(&d, at);
            if !self.is_read(&entry, &[d.provider.as_deref()]) {
                self.forget(&entry)?;
            }
        }
        let entry = self.new_entry(&d, &store);
        let title = t("title.keys");
        let list = self.want(&title, &store, json!({"type": "list"}))?;
        if let Some(e) = why(list) {
            return Ok(self.failed(d, &title, "", &e));
        }
        if let Some(refs) = refs_with(list, &entry.1, d.text("endpoint")) {
            let title = t("title.entry");
            let patch = json!({"type": "update_agent", "id": store, "refs": refs});
            let r = self.want(&title, "kernel", patch)?;
            if let Some(e) = why(r) {
                return Ok(self.failed(d, &title, "", &e));
            }
        }
        let help = say("key.help", &[("command", &self.command(&entry))]);
        let named = json!({"store": entry.0, "ref": entry.1});
        d.set.insert("credentials".into(), named);
        d.at = Some(store);
        Ok(self.ask("key", d, noted(note, t("key")), vec![t("key.saved")], help))
    }

    /// Whether a provider other than `but` reads `entry`.
    fn is_read(&self, (store, entry): &Entry, but: &[Option<&str>]) -> bool {
        let names = |p: &There| {
            p.credentials["store"] == store.as_str() && p.credentials["ref"] == entry.as_str()
        };
        let others = |p: &&There| !but.contains(&Some(p.id.as_str()));
        self.cfg.there.iter().filter(others).any(names)
    }

    fn forget(&self, (store, entry): &Entry) -> Step<()> {
        let gone = json!({"type": "forget", "ref": entry});
        self.want(&t("title.forget"), store, gone)?;
        Ok(())
    }

    /// The id of a provider to be made. One made here before that serves nobody is removed
    /// first; an agent of anyone else keeps its id.
    fn fresh_id(&self, d: &Draft) -> Step<String> {
        let read = json!({"type": "reflect", "tree": "ids"});
        let own = self.want(&t("title.own"), &self.cfg.me, read)?;
        let running = d.old.as_ref().map(|o| o.provider.as_str());
        let mut id = self.provider_id();
        let mut n = 1;
        // one another chat was put on is that chat's too
        let free = |id: &str| among(own, id) && self.serves(id).is_empty();
        while running == Some(id.as_str()) || (self.there(&id)? && !free(&id)) {
            n += 1;
            id = format!("{}_{n}", self.provider_id());
        }
        if among(own, &id) {
            let gone = json!({"type": "delete_agent", "id": id});
            self.want(&t("title.remove_new"), "kernel", gone)?;
        }
        Ok(id)
    }

    fn model(&self, d: Draft, note: &str) -> Act {
        let list = t("model.list");
        let help = say("model.help", &[("list", &list)]);
        self.ask("model", d, noted(note, t("model")), vec![list], help)
    }

    /// The models of the server: the provider is made (or changed) first, only it can ask.
    fn models(&self, mut d: Draft) -> Step<Act> {
        self.ensure(&mut d)?;
        let id = d.provider.clone().unwrap_or_default();
        let r = self.want(&t("title.models"), &id, json!({"type": "models"}))?;
        let names: Vec<String> = r["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| Some(m.as_str()?.to_string()))
            .collect();
        if names.is_empty() {
            let e = why(r).unwrap_or_else(|| t("settings.none"));
            return Ok(self.model(d, &say("model.none", &[("why", &e)])));
        }
        let n = names.len().to_string();
        let help = if names.len() > SHOWN {
            say(
                "model.pick.more",
                &[("n", &n), ("shown", &SHOWN.to_string())],
            )
        } else {
            say("model.pick.help", &[("n", &n)])
        };
        let options = names.into_iter().take(SHOWN).collect();
        Ok(self.ask("pick", d, t("model.pick"), options, help))
    }

    fn settings(&self, d: Draft, note: &str) -> Act {
        let mut now = setting_lines(&d);
        if now.is_empty() {
            now.push(t("settings.none"));
        }
        let mut options = vec![t("settings.keep")];
        options.extend(SETTINGS.iter().map(|s| t(&format!("settings.{s}"))));
        let help = say("settings.help", &[("now", &now.join(", "))]);
        self.ask("settings", d, noted(note, t("settings")), options, help)
    }

    fn setting(&self, d: Draft, s: &str, note: &str) -> Act {
        let mut options = Vec::new();
        if s == "effort" {
            options.extend(EFFORTS.map(String::from));
        }
        let unset = t("set.unset");
        let help = say("set.help", &[("unset", &unset)]);
        options.push(unset);
        let text = noted(note, t(&format!("set.{s}")));
        self.ask(&format!("set:{s}"), d, text, options, help)
    }

    fn setting_answer(&self, mut d: Draft, s: &str, picked: Option<String>, typed: &str) -> Act {
        // a number is a value here, never the place of an option
        let typed = typed.trim();
        let unset =
            picked.as_deref() == Some(TEXTS.text("set.unset")) && typed.parse::<f64>().is_err();
        let whole = || {
            typed
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
                .map(|n| json!(n))
        };
        let value = match s {
            _ if unset => Some(Value::Null),
            "effort" => match picked {
                Some(p) if p == TEXTS.text("set.unset") => Some(Value::Null),
                p => p.map(|p| json!(p)),
            },
            "temperature" => typed
                .parse::<f64>()
                .ok()
                .filter(|n| (0.0..=2.0).contains(n))
                .map(|n| json!(n)),
            _ => whole(),
        };
        let Some(value) = value else {
            return self.setting(d, s, &say("set.bad", &[("answer", &short(typed))]));
        };
        if s == "context_window" {
            d.window = Some(value);
        } else if value.is_null() {
            d.set.remove(s);
        } else {
            d.set.insert(s.to_string(), value);
        }
        self.settings(d, "")
    }

    /// What the draft says, a line each.
    fn lines(&self, d: &Draft) -> Vec<String> {
        let mut out = vec![say("sum.provider", &[("v", &label(&d.name))])];
        for f in &d.ask {
            if let Some(v) = d.set.get(&f.name).filter(|_| f.name != "endpoint") {
                out.push(format!("{} {}", f.name, shown(v)));
            }
        }
        if !d.text("endpoint").is_empty() {
            out.push(d.text("endpoint").to_string());
        }
        out.push(say("sum.model", &[("v", d.text("model"))]));
        match d.set.get("credentials") {
            Some(c) => out.push(say("sum.key", &[("store", &shown(&c["store"]))])),
            None if d.keyed.is_some() => out.push(t("sum.no_key")),
            None => {}
        }
        out.extend(setting_lines(d));
        let serves = self.serves(d.provider.as_deref().unwrap_or(""));
        if !serves.is_empty() {
            out.push(say("sum.serves", &[("chats", &serves.join(", "))]));
        }
        out
    }

    fn sum_text(&self, d: &Draft) -> String {
        let lines = self.lines(d).join(", ");
        say("sum", &[("chat", &self.cfg.chat), ("lines", &lines)])
    }

    /// One part is asked for again; the others stay.
    fn part(&self, mut d: Draft, picked: &str) -> Step<Act> {
        let is = |key: &str| picked == TEXTS.text(key);
        if is("part.model") {
            d.set.remove("model");
        } else if is("part.key") {
            d.saved = false;
            d.key = None;
            d.store = None;
        } else if is("part.endpoint") {
            return Ok(self.field(
                d,
                &Field {
                    name: "endpoint".into(),
                    ..Field::default()
                },
                "",
            ));
        } else if is("part.settings") {
            d.settled = false;
        } else if is("part.kind") {
            return self.kinds(d, "");
        } else if is("part.undo") {
            return self.undo(d);
        } else if is("part.test") {
            return self.apply(d);
        }
        self.go_on(d, "")
    }

    // ── the changes ─────────────────────────────────────────────────────

    /// The provider stands as the draft says: made when it is not there, changed where it differs.
    fn ensure(&self, d: &mut Draft) -> Step<()> {
        let Some(id) = d.provider.clone() else {
            let id = self.fresh_id(d)?;
            let title = t("title.make_provider");
            let mut make = json!({"type": "create_agent", "parent_id": self.cfg.me,
                "handler_module": d.module, "id": id});
            for (k, v) in &d.set {
                make[k] = v.clone();
            }
            let r = self.want(&title, "kernel", make)?;
            if let Some(e) = why(r) {
                return Err(Box::new(self.failed(d.clone(), &title, code(r), &e)));
            }
            d.provider = Some(shown(&r["id"]));
            d.now = d.set.clone();
            return Ok(());
        };
        let mut patch = d.changed();
        if d.picked.is_some() || !self.serves(&id).is_empty() {
            // the chat's own record names its model: the others keep theirs
            patch.remove("model");
        }
        if !patch.is_empty() {
            let title = t("title.change_provider");
            let mut change = json!({"type": "update_agent", "id": id});
            for (k, v) in patch {
                change[k] = v;
            }
            let r = self.want(&title, "kernel", change)?;
            if let Some(e) = why(r) {
                return Err(Box::new(self.failed(d.clone(), &title, code(r), &e)));
            }
            d.now = d.set.clone();
        }
        Ok(())
    }

    /// `Apply`: the provider, one short request, then the chat runs on it: its record changes
    /// only once the model answered.
    fn apply(&self, mut d: Draft) -> Step<Act> {
        self.ensure(&mut d)?;
        let chat = &self.cfg.chat;
        let id = d.provider.clone().unwrap_or_default();
        let title = t("title.test");
        let mut test = json!({"type": "complete", "rid": format!("{}~1", self.cfg.chat),
            "messages": [{"role": "user", "content": t("test.ask")}]});
        if !d.text("model").is_empty() {
            test["model"] = json!(d.text("model"));
        }
        let r = self.want(&title, &id, test)?;
        if let Some(e) = why(r) {
            return Ok(self.failed(d, &title, code(r), &e));
        }
        // the server may have named the model itself
        if d.text("model").is_empty() {
            if let Some(m) = r["model"].as_str() {
                d.set.insert("model".into(), json!(m));
            }
        }
        let mut patch = json!({"type": "update_agent", "id": chat});
        let mut wanted = vec![
            ("provider_id", json!(id)),
            ("model", json!(d.text("model"))),
        ];
        wanted.extend(d.window.clone().map(|w| ("context_window", w)));
        let mut changed = false;
        for (k, v) in wanted {
            if d.chat.get(k).unwrap_or(&Value::Null) != &v {
                patch[k] = v;
                changed = true;
            }
        }
        if changed {
            let title = say("title.change_chat", &[("chat", chat)]);
            let r = self.want(&title, "kernel", patch)?;
            if let Some(e) = why(r) {
                return Ok(self.failed(d, &title, code(r), &e));
            }
        }
        // the provider it ran on goes, when it served this chat alone
        let alone = |o: &&Old| o.ours && o.provider != id && self.serves(&o.provider).is_empty();
        let removed = d.old.as_ref().filter(alone).map(|o| o.provider.as_str());
        if let Some(old) = removed {
            let gone = json!({"type": "delete_agent", "id": old});
            self.want(&t("title.remove"), "kernel", gone)?;
        }
        // and so does the key only that one read
        let was = d.old.as_ref().and_then(|o| self.cfg.entry_of(&o.set));
        let unread = |w: &Entry| {
            self.cfg.entry_of(&d.set).as_ref() != Some(w)
                && !self.is_read(w, &[Some(id.as_str()), removed])
        };
        if let Some(was) = was.filter(unread) {
            self.forget(&was)?;
        }
        let same = d
            .old
            .as_ref()
            .is_some_and(|o| o.provider == id && o.set == d.set);
        Ok(Act::Say(if same && !changed {
            say("tested", &[("chat", chat)])
        } else {
            self.ran("done", &d.name, d.text("model"))
        }))
    }

    fn ran(&self, key: &str, name: &str, model: &str) -> String {
        say(
            key,
            &[
                ("chat", &self.cfg.chat),
                ("provider", &label(name)),
                ("model", model),
            ],
        )
    }

    /// A step was refused: what it says, and the part that may have caused it first.
    fn failed(&self, d: Draft, what: &str, reason: &str, e: &str) -> Act {
        let mut options = parts(&d, cause(reason, e));
        options.insert(options.len().min(3), t("part.test"));
        if d.old.as_ref().is_some_and(|o| o.worked) {
            options.push(t("part.undo"));
        }
        let help = say("fail.help", &[("what", what), ("why", e)]);
        self.ask("fail", d, t("fail"), options, help)
    }

    /// `Put the old values back`: a new provider goes, a changed one gets its values.
    fn undo(&self, mut d: Draft) -> Step<Act> {
        if let Some(was) = d.picked.clone() {
            d.set = was;
            self.ensure(&mut d)?;
        }
        let Some(old) = d.old.clone() else {
            return self.enter("");
        };
        let new = d.provider.clone().filter(|p| *p != old.provider);
        if d.picked.is_some() {
            // nothing was made: the chat never left the old one
        } else if let Some(new) = new {
            let gone = json!({"type": "delete_agent", "id": new});
            self.want(&t("title.remove_new"), "kernel", gone)?;
        } else if d.provider.is_some() {
            d.set = old.set.clone();
            self.ensure(&mut d)?;
        }
        let model = old.set.get("model").map(shown).unwrap_or_default();
        Ok(Act::Say(self.ran("undone", &old.name, &model)))
    }
}

/// Whether the `tree` of a reply names `id`.
fn among(ids: &Value, id: &str) -> bool {
    let tree = ids["tree"].as_array();
    tree.is_some_and(|t| t.iter().any(|v| v == id))
}

/// The bundle an agent runs, from its `reflect`.
fn bundle(reflected: &Value) -> String {
    let module = shown(&reflected["handler_module"]);
    bundle_name(&module).to_string()
}

/// The draft with `field` set.
fn with(mut d: Draft, field: &str, v: Value) -> Draft {
    d.set.insert(field.to_string(), v);
    d
}

/// The parts a person may change, `first` at the front.
fn parts(d: &Draft, first: &str) -> Vec<String> {
    let mut keys = vec!["part.model"];
    if d.keyed.is_some() {
        keys.push("part.key");
    }
    if !d.text("endpoint").is_empty() {
        keys.push("part.endpoint");
    }
    keys.extend(["part.settings", "part.kind"]);
    if let Some(at) = keys.iter().position(|k| *k == first) {
        let k = keys.remove(at);
        keys.insert(0, k);
    }
    keys.into_iter().map(t).collect()
}

/// The part a failure points at: by the refusal's reason, else by the status in its text.
fn cause(reason: &str, text: &str) -> &'static str {
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    match reason {
        "unauthorized" => "part.key",
        "not_found" => "part.model",
        "transport_error" => "part.endpoint",
        _ if has(&["401", "403", "credential"]) => "part.key",
        _ if has(&["404"]) => "part.model",
        _ => "part.endpoint",
    }
}

fn code(body: &Value) -> &str {
    body["reason"].as_str().unwrap_or("")
}

/// The answers a declared type offers: the texts it lists, between bars.
fn choices(ty: &str) -> Vec<String> {
    let words: Vec<&str> = ty
        .split('|')
        .map(|w| w.trim().trim_matches(['"', '\'']))
        .collect();
    if words.len() < 2 || words.iter().any(|w| w.is_empty() || w.contains(' ')) {
        return Vec::new();
    }
    words.into_iter().map(String::from).collect()
}

/// A typed text as the declared type takes it: a list by its words, a number, else the text.
fn typed_as(ty: &str, typed: &str) -> Value {
    if ty.starts_with("list") || ty.starts_with('[') || ty.starts_with("array") {
        return json!(typed.split_whitespace().collect::<Vec<_>>());
    }
    if ty.starts_with("int") || ty.starts_with("number") {
        if let Ok(n) = serde_json::from_str::<Value>(typed) {
            return n;
        }
    }
    json!(typed)
}

/// The store's entries with `entry` for `address`; `None`: it stands there already.
fn refs_with(list: &Value, entry: &str, address: &str) -> Option<Value> {
    let mut refs = Map::new();
    for r in list["refs"].as_array().into_iter().flatten() {
        let name = r["ref"].as_str()?;
        if name == entry && r["host"].as_str() == Some(host(address).as_str()) {
            return None;
        }
        let mut kept = r.clone();
        if let Some(m) = kept.as_object_mut() {
            m.remove("ref");
            // the names an environment gives stand in `env` alone
            if m.contains_key("env") {
                m.remove("fields");
            }
        }
        refs.insert(name.to_string(), kept);
    }
    refs.insert(
        entry.to_string(),
        json!({"host": host(address), "fields": [API_KEY]}),
    );
    Some(Value::Object(refs))
}

fn setting_lines(d: &Draft) -> Vec<String> {
    let mut out = Vec::new();
    for s in SETTINGS {
        let v = match s {
            "context_window" => d.window.as_ref(),
            _ => d.set.get(s),
        };
        if let Some(v) = v.filter(|v| !v.is_null()) {
            out.push(format!(
                "{} {}",
                t(&format!("settings.{s}")).to_lowercase(),
                shown(v)
            ));
        }
    }
    out
}

/// A question with a line over it.
fn noted(note: &str, text: String) -> String {
    if note.is_empty() {
        text
    } else {
        format!("{note}\n{text}")
    }
}

/// An answer as a line repeats it.
fn short(answer: &str) -> String {
    answer.trim().chars().take(60).collect()
}
