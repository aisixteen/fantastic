//! Tests of the setup script: its next answer to a conversation written here. The whole way on
//! the first-run tree is `src/tui/tests/setup_chat.rs`.

use super::script::{self, next, Cfg, Got, Next, Store, There};
use fantastic_ai::grammar::Grammar;
use fantastic_ai::tool_parse::calls_of;
use serde_json::{json, Map, Value};

fn cfg() -> Cfg {
    Cfg {
        me: "setup".into(),
        chat: "lead".into(),
        makes: ["new_backend", "ollama_backend", "responses_backend"]
            .map(String::from)
            .to_vec(),
        entry: script::entry_name("lead", "0a1b2c3d4e5f"),
        stores: vec![store("keys", "file")],
        program: "fantastic".into(),
        state: "/work/.fantastic".into(),
        ..Cfg::default()
    }
}

fn store(id: &str, backend: &str) -> Store {
    Store {
        id: id.into(),
        backend: backend.into(),
    }
}

/// A conversation with the script; what it asks other agents for is answered by the test.
struct Talk {
    messages: Vec<Value>,
    got: Got,
    pid: i64,
    cfg: Cfg,
}

impl Talk {
    fn new() -> Self {
        let mut t = Self {
            messages: Vec::new(),
            got: Got::new(),
            pid: 100,
            cfg: cfg(),
        };
        t.hears(fantastic_ai::setup::opening().into());
        t
    }

    fn hears(&mut self, text: String) {
        self.messages.push(json!({"role": "user", "content": text}));
    }

    /// The script's next step is the call of `verb`, which gets `body`.
    fn call(&mut self, verb: &str, body: &Value) -> Value {
        match next(&self.messages, &self.got, &self.cfg) {
            Next::Call(c) => {
                assert_eq!(c.payload["type"], verb, "{}", c.payload);
                self.got.push((c.title, body.clone()));
                c.payload
            }
            Next::Text(t) => panic!("not {verb}: {t}"),
        }
    }

    /// The script's answer.
    fn text(&mut self) -> String {
        match next(&self.messages, &self.got, &self.cfg) {
            Next::Text(t) => {
                self.got.clear();
                self.messages
                    .push(json!({"role": "assistant", "content": t}));
                t
            }
            Next::Call(c) => panic!("a call, not an answer: {} {}", c.target, c.payload),
        }
    }

    /// The answer is a question, asked in the chat it sets up; its payload. The chat's reply is
    /// heard, then the words beside the question.
    fn question(&mut self) -> Map<String, Value> {
        let q = self.question_unheard();
        self.replied(self.pid);
        q
    }

    /// The same, and the chat's reply to it is still on its way.
    fn question_unheard(&mut self) -> Map<String, Value> {
        let text = self.text();
        let call = calls_of(Grammar::shipped(), &text).pop();
        let c = call
            .unwrap_or_else(|| panic!("no question: {text}"))
            .arguments;
        assert_eq!(c["target_id"], "lead", "{c:?}");
        let q = c["payload"].as_object().cloned().unwrap();
        assert_eq!(q["type"], "inquiry");
        self.pid += 1;
        q
    }

    /// The chat's reply to the question `re`.
    fn replied(&mut self, re: i64) {
        self.hears(format!(
            "[reply to {re} · lead inquiry · \"a question\" · ↑1]\n{}",
            json!({"accepted": true, "re": re})
        ));
    }

    /// The next answer is a question; its text and its options. It stands under the last pid.
    fn asks(&mut self) -> (String, Vec<String>) {
        let q = self.question();
        let help = self.text();
        assert!(calls_of(Grammar::shipped(), &help).is_empty(), "{help}");
        let options = q.get("options").and_then(Value::as_array).cloned();
        (
            q["text"].as_str().unwrap().to_string(),
            options
                .unwrap_or_default()
                .iter()
                .map(|o| o.as_str().unwrap().to_string())
                .collect(),
        )
    }

    fn answer(&mut self, text: &str) {
        let re = self.pid;
        self.hears(format!("[from tui · re {re}]\n{text}"));
    }
}

/// The chat has no provider.
fn bare() -> Value {
    json!({"id": "lead", "provider_id": null, "model": null, "context_window": 32768})
}

/// A PROVIDER IT NEVER HEARD OF is offered by its name, and its record says what to ask: a
/// text, a list by its words, a choice as buttons. Its key is asked for only if it takes one.
#[test]
fn a_provider_added_later_is_set_up_by_its_own_record() {
    let mut t = Talk::new();
    t.call("reflect", &bare());
    t.call(
        "reflect",
        &json!({"bundles": ["ai_chat", "new_backend", "ollama_backend"]}),
    );
    let (_, options) = t.asks();
    assert_eq!(options, ["Ollama", "new_backend"]);
    t.answer("new_backend");
    let field = |name: &str, ty: &str, required: bool| json!({"name": name, "type": ty, "required": required, "hint": format!("the {name}")});
    t.call("reflect", &json!({"bundles": [{"name": "new_backend", "handler_module": "new_backend.tools", "schema": {"fields": [
        field("place", "string", true), field("parts", "list of string", true), field("mode", "'fast'|'slow'", true),
        field("extra", "string", false), field("memory_store_id", "string", true)]}}]}));
    assert_eq!(t.asks().0, "place?");
    t.answer("here");
    assert_eq!(t.asks().0, "parts?");
    t.answer("one two");
    assert_eq!(
        t.asks(),
        ("mode?".into(), vec!["fast".into(), "slow".into()])
    );
    t.answer("middling");
    let (again, options) = t.asks();
    assert_eq!(again, "\"middling\" is none of the answers.\nmode?");
    assert_eq!(options, ["fast", "slow"]);
    t.answer("2");
    assert_eq!(t.asks().0, "Which model?");
    t.answer("m1");
    t.asks();
    t.answer("1");
    let (sum, _) = t.asks();
    assert_eq!(
        sum,
        "lead: provider new_backend, place here, parts one two, mode slow, model m1"
    );
    t.answer("Apply");
    t.call("reflect", &json!({"tree": ["setup", "someone"]}));
    t.call(
        "reflect",
        &json!({"tree": ["kernel_state", "setup", "lead"]}),
    );
    let p = t.call("create_agent", &json!({"id": "lead_provider"}));
    assert_eq!(
        (&p["handler_module"], &p["parent_id"]),
        (&json!("new_backend.tools"), &json!("setup"))
    );
    assert_eq!(
        (&p["parts"], &p["mode"]),
        (&json!(["one", "two"]), &json!("slow"))
    );
    t.call("complete", &json!({"text": "ready", "model": "m1"}));
    // the chat's record changes last: only once the model answered
    let chat = t.call("update_agent", &json!({"id": "lead"}));
    assert_eq!(
        chat,
        json!({"type": "update_agent", "id": "lead", "provider_id": "lead_provider", "model": "m1"})
    );
    let done = t.text();
    assert!(
        done.starts_with("Done: `lead` runs on new_backend, model m1."),
        "{done}"
    );
}

/// The replies that show a lead on `provider`, its last message being `last`.
fn there(t: &mut Talk, last: &Value) {
    t.call(
        "reflect",
        &json!({"id": "lead", "provider_id": "p", "model": "m1"}),
    );
    t.call(
        "reflect",
        &json!({"tree": ["kernel_state", "setup", "lead", "p"]}),
    );
    t.call(
        "reflect",
        &json!({"id": "p", "parent_id": "elsewhere", "handler_module": "openai_backend.tools",
                              "endpoint": "http://h:1/v1", "model": "m0", "temperature": 0.2}),
    );
    t.call(
        "history",
        &json!({"rows": [last, {"kind": "notice", "role": "user"}]}),
    );
}

/// WHOEVER MADE THE LEAD, the chat opens on what it is; a failed last request puts the part
/// that caused it first. A provider of someone else's is changed, never deleted.
#[test]
fn it_opens_on_what_there_is_and_on_what_failed() {
    let mut t = Talk::new();
    there(&mut t, &json!({"role": "assistant", "head": "hi"}));
    let (text, options) = t.asks();
    assert_eq!(
        text,
        "lead is already set up: it uses OpenAI-compatible server, model m1. Go back, or change something?"
    );
    assert_eq!(
        options,
        [
            "Go back",
            "Model",
            "Key",
            "Address",
            "Settings",
            "Other provider",
            "Test"
        ]
    );

    for (error, first) in [
        ("401 wrong key", "Key"),
        ("404 no such model", "Model"),
        ("no answer", "Address"),
    ] {
        let mut t = Talk::new();
        there(&mut t, &json!({"kind": "error", "head": error}));
        let (text, options) = t.asks();
        assert!(
            text.starts_with(&format!("Its last request failed: {error}\n")),
            "{text}"
        );
        assert_eq!(options[0], first, "{error}");
    }

    // only the picked part changes: one field, on the provider that is there
    t.answer("Address");
    there(&mut t, &json!({"role": "assistant"}));
    t.asks();
    t.answer("http://h:2/v1");
    t.asks();
    t.answer("Apply");
    let patch = t.call("update_agent", &json!({"id": "p"}));
    let mut fields: Vec<&String> = patch.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["endpoint", "id", "type"], "{patch}");
    t.call("complete", &json!({"text": "ready"}));
    assert!(t.text().starts_with("Done: "));

    // and nothing at all when the person leaves it
    let mut t = Talk::new();
    there(&mut t, &json!({"role": "assistant"}));
    t.asks();
    t.answer("Go back");
    assert!(t.text().starts_with("Nothing changed."));
}

/// A provider that is there: `p` as [`there`] shows it, or another.
fn made(id: &str, serves: &[&str]) -> There {
    There {
        id: id.into(),
        name: "openai_backend".into(),
        model: "m0".into(),
        credentials: json!({"store": "keys", "ref": script::entry_name(id, "0a1b2c3d4e5f")}),
        serves: serves.iter().map(|s| (*s).to_string()).collect(),
        open: true,
    }
}

/// ONE THAT IS THERE comes first, and is only wired: its record keeps its model, which other
/// chats run on; one the chat may not call is not offered.
#[test]
fn a_provider_that_is_there_is_wired_and_not_changed() {
    let mut t = Talk::new();
    let shut = There {
        open: false,
        ..made("shut", &[])
    };
    t.cfg.there = vec![made("q", &["worker"]), shut];
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
    let (_, options) = t.asks();
    assert_eq!(options, ["Use q (OpenAI-compatible server, m0)", "Ollama"]);
    t.answer("1");
    let q = json!({"id": "q", "parent_id": "setup", "handler_module": "openai_backend.tools",
                   "endpoint": "http://h:1/v1", "model": "m0"});
    t.call("reflect", &q);
    let (sum, _) = t.asks();
    assert_eq!(sum, "lead: provider OpenAI-compatible server, http://h:1/v1, model m0, no key, also used by worker: a new key, address or setting changes it for them too");
    t.answer("Change something");
    t.asks();
    t.answer("Model");
    t.asks();
    t.answer("m2");
    t.asks();
    t.answer("Apply");
    let test = t.call("complete", &json!({"text": "ready"}));
    assert_eq!(test["model"], "m2");
    let chat = t.call("update_agent", &json!({"id": "lead"}));
    assert_eq!(
        chat,
        json!({"type": "update_agent", "id": "lead", "provider_id": "q", "model": "m2"})
    );
    assert!(t.text().starts_with("Done: "));
}

/// THE ONE IT LEAVES goes only when no other chat runs on it.
#[test]
fn a_provider_another_chat_runs_on_stays() {
    for serves in [&["worker"][..], &[]] {
        let mut t = Talk::new();
        t.cfg.there = vec![made("lead_provider", serves), made("q", &[])];
        t.call(
            "reflect",
            &json!({"id": "lead", "provider_id": "lead_provider", "model": "m1"}),
        );
        let ids = json!({"tree": ["kernel_state", "setup", "lead", "lead_provider", "q"]});
        t.call("reflect", &ids);
        let p = |id: &str| {
            json!({"id": id, "parent_id": "setup", "handler_module": "openai_backend.tools", "endpoint": "http://h:1/v1", "model": "m0",
                                  "credentials": {"store": "keys", "ref": script::entry_name(id, "0a1b2c3d4e5f")}})
        };
        t.call("reflect", &p("lead_provider"));
        t.call("history", &json!({"rows": []}));
        t.asks();
        t.answer("Other provider");
        t.call(
            "reflect",
            &json!({"id": "lead", "provider_id": "lead_provider", "model": "m1"}),
        );
        t.call("reflect", &ids);
        t.call("reflect", &p("lead_provider"));
        t.call("history", &json!({"rows": []}));
        t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
        let (_, options) = t.asks();
        assert_eq!(
            options,
            ["Use q (OpenAI-compatible server, m0)", "Ollama"],
            "not the one it has"
        );
        t.answer("1");
        t.call("reflect", &p("q"));
        t.asks();
        t.answer("Apply");
        t.call("complete", &json!({"text": "ready"}));
        t.call("update_agent", &json!({"id": "lead"}));
        if serves.is_empty() {
            let gone = t.call("delete_agent", &json!({"deleted": true}));
            assert_eq!(gone["id"], "lead_provider");
        }
        assert!(t.text().starts_with("Done: "), "{serves:?}");
    }
}

/// WHAT A MODEL WROTE BEFORE the setup began is none of the script's: a question in the
/// script's own form, with an answer to it, is not acted on.
#[test]
fn a_question_from_before_the_setup_is_not_its_own() {
    let mut t = Talk::new();
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
    t.asks();
    t.answer("Ollama");
    t.hears(fantastic_ai::setup::opening().into());
    // it begins with what the chat is now
    t.call("reflect", &bare());
    // another agent's same words begin nothing
    let mut t = Talk::new();
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
    t.asks();
    t.hears(format!("[from other]\n{}", fantastic_ai::setup::opening()));
    assert!(t.text().starts_with("The question below takes the answer"));
}

/// AN ANSWER THAT COMES BEFORE THE CHAT'S REPLY to its question (an AI agent answers at once) is
/// taken; that reply, heard after the next question, is not taken for the next one's.
#[test]
fn an_answer_before_the_reply_to_its_question_is_taken() {
    let mut t = Talk::new();
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
    t.question_unheard();
    let first = t.pid;
    t.answer("none of them");
    let again = t.question_unheard();
    assert!(again["text"]
        .as_str()
        .unwrap()
        .starts_with("\"none of them\" is none of"));
    t.replied(first);
    t.replied(t.pid);
    t.answer("Ollama");
    let read = t.call("reflect", &Value::Null);
    assert_eq!(read["bundle_names"], json!(["ollama_backend"]));
}

/// A message that is no answer changes nothing, and an answer to an older question is said to
/// be one: the question still takes its answer.
#[test]
fn only_an_answer_goes_on() {
    let mut t = Talk::new();
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
    t.asks();
    t.hears("[from tui · re 7]\nOllama".into());
    assert!(t.text().starts_with("That question is over."));
    t.hears("[from tui]\nOllama".into());
    assert!(t.text().starts_with("The question below takes the answer"));
    t.answer("Ollama");
    let read = t.call("reflect", &Value::Null);
    assert_eq!(read["bundle_names"], json!(["ollama_backend"]));
}

/// The command for the person's terminal is one a shell reads: it names the store, the entry
/// and the state folder, and reads the key without showing it.
#[test]
fn a_provider_that_must_have_a_key_gets_a_command_and_no_key() {
    let mut t = Talk::new();
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["responses_backend"]}));
    t.asks();
    t.answer("OpenAI");
    t.call("reflect", &json!({"bundles": [{"name": "responses_backend", "handler_module": "responses_backend.tools", "schema": {"fields": [
        {"name": "endpoint", "type": "string", "required": true, "hint": "h"}, {"name": "credentials", "type": "object", "required": true, "hint": "h"}]}}]}));
    let (_, options) = t.asks();
    assert_eq!(
        options,
        ["https://api.openai.com/v1/responses"],
        "the usual address is offered, not filled in"
    );
    t.answer("1");
    // the entries there stay beside the new one
    t.call(
        "list",
        &json!({"refs": [{"ref": "mine", "host": "h", "fields": ["api_key"]}]}),
    );
    let entry = t.call("update_agent", &json!({"id": "keys"}));
    assert_eq!(
        entry["refs"],
        json!({"mine": {"host": "h", "fields": ["api_key"]},
        "lead_key_0a1b2c3d": {"host": "api.openai.com", "fields": ["api_key"]}})
    );
    let q = t.question();
    assert_eq!(q["options"], json!(["Key is saved"]));
    let help = t.text();
    let command = help.lines().find(|l| l.starts_with("read -rs")).unwrap();
    assert!(
        command.contains("send --statedir '/work/.fantastic' '{"),
        "{command}"
    );
    assert!(
        command.contains(r#""ref":"lead_key_0a1b2c3d""#) && command.contains("$env:FANTASTIC_KEY"),
        "{command}"
    );
}

/// WHERE THE KEY IS KEPT is asked where there is more than one place. The entry and the command are
/// of the place picked; a person who changes their mind leaves no key in the other one.
#[test]
fn a_person_picks_the_store_of_a_new_key() {
    let mut t = Talk::new();
    t.cfg.stores = vec![store("keys", "file"), store("chain", "keychain")];
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["responses_backend"]}));
    t.asks();
    t.answer("OpenAI");
    t.call("reflect", &json!({"bundles": [{"name": "responses_backend", "handler_module": "responses_backend.tools", "schema": {"fields": [
        {"name": "endpoint", "type": "string", "required": true, "hint": "h"}, {"name": "credentials", "type": "object", "required": true, "hint": "h"}]}}]}));
    t.asks();
    t.answer("1");
    let places = [
        "In a file (keys)",
        "In the keychain of this computer (chain)",
    ];
    let (text, options) = t.asks();
    assert_eq!(text, "Where is the key to be kept?");
    assert_eq!(options, places);
    t.answer("on paper");
    let (again, options) = t.asks();
    assert_eq!(
        again,
        "\"on paper\" is none of the answers.\nWhere is the key to be kept?"
    );
    assert_eq!(options, places);

    // the entry of a store: declared there, named by the command
    let saved_in = |t: &mut Talk, id: &str| {
        t.call("list", &json!({"refs": []}));
        let entry = t.call("update_agent", &json!({"id": id}));
        assert_eq!(entry["id"], id);
        assert_eq!(t.question()["options"], json!(["Key is saved"]));
        let help = t.text();
        assert!(help.contains(&format!(r#""target":"{id}""#)), "{help}");
        t.answer("1");
    };
    t.answer("2");
    saved_in(&mut t, "chain");
    t.asks();
    t.answer("m1");
    t.asks();
    t.answer("1");
    assert!(t.asks().0.contains("key saved in chain"));

    // another place after all
    t.answer("Change something");
    t.asks();
    t.answer("Key");
    assert_eq!(t.asks().1, places);
    t.answer("1");
    let gone = t.call("forget", &json!({"forgotten": true}));
    assert_eq!(gone["ref"], "lead_key_0a1b2c3d");
    saved_in(&mut t, "keys");
    assert!(t.asks().0.contains("key saved in keys"));
}

/// Two projects of one person share the key stores: a chat of the same name has another entry in
/// each, and the entry another project made is not this setup's to forget.
#[test]
fn a_key_of_another_project_is_not_this_ones() {
    assert_ne!(
        script::entry_name("lead", "0a1b2c3d4e5f"),
        script::entry_name("lead", "ffffffff4e5f")
    );
    let mut t = Talk::new();
    t.cfg.stores = vec![store("keys", "file"), store("chain", "keychain")];
    let of = |guid: &str| {
        let named = json!({"store": "keys", "ref": script::entry_name("lead", guid)});
        json!({"credentials": named}).as_object().cloned().unwrap()
    };
    assert!(t.cfg.entry_of(&of("0a1b2c3d4e5f")).is_some());
    assert!(t.cfg.entry_of(&of("ffffffff4e5f")).is_none());
}

/// A chat with no provider whose setup may be done over MCP.
fn exposing(mcp: Option<&str>, shared: bool) -> Talk {
    let mut t = Talk::new();
    t.cfg.exposes = true;
    t.cfg.exe = "/opt/fantastic".into();
    t.cfg.mcp = mcp.map(String::from);
    t.cfg.shared = shared;
    t
}

/// The question who does it, answered with `with`.
fn who(t: &mut Talk, with: &str) {
    t.call("reflect", &bare());
    let (text, options) = t.asks();
    assert!(text.contains("Who does it?"), "{text}");
    assert_eq!(options, ["Expose MCP", "I do it here"]);
    t.answer(with);
}

/// `Expose MCP` (#1479): the record names the agent, then the one agent is made; the chat shows
/// the command and stays on it until the provider is there.
#[test]
fn an_mcp_agent_is_put_up_for_the_setup() {
    let mut t = exposing(None, false);
    who(&mut t, "Expose MCP");
    // an agent of that id is somebody's
    t.call("reflect", &json!({"tree": ["setup", "lead", "setup_mcp"]}));
    let name = t.call("update_agent", &json!({"id": "setup"}));
    assert_eq!(
        name,
        json!({"type": "update_agent", "id": "setup", "mcp_setup_id": "setup_mcp_2"})
    );
    let made = t.call("create_agent", &json!({"id": "setup_mcp_2"}));
    assert_eq!(
        made,
        json!({"type": "create_agent", "parent_id": "setup", "handler_module": "web_mcp.tools", "id": "setup_mcp_2"})
    );
    let q = t.question();
    assert_eq!(q["options"], json!(["Check", "I do it here"]));
    let help = t.text();
    assert!(
        help.contains("'/opt/fantastic' mcp --statedir '/work/.fantastic'"),
        "{help}"
    );

    // checked too early: the same question, on the agent that is there
    t.cfg.mcp = Some("setup_mcp_2".into());
    let ids = json!({"tree": ["setup", "lead", "setup_mcp_2"]});
    t.answer("Check");
    t.call("reflect", &bare());
    t.call("reflect", &ids);
    let (text, _) = t.asks();
    assert!(
        text.starts_with("There is no agent \"lead_provider\" yet.\nAn MCP server"),
        "{text}"
    );

    // it is no provider: never offered as one
    assert!(!t.cfg.makes.iter().any(|m| m.contains("mcp")));
}

/// What could not be made is said, and the record names nothing.
#[test]
fn an_mcp_agent_that_is_refused_is_named_no_more() {
    let mut t = exposing(None, false);
    who(&mut t, "Expose MCP");
    t.call("reflect", &json!({"tree": ["setup", "lead"]}));
    t.call("update_agent", &json!({"id": "setup"}));
    t.call(
        "create_agent",
        &json!({"error": "no line", "reason": "not_allowed"}),
    );
    let back = t.call("update_agent", &json!({"id": "setup"}));
    assert_eq!(back["mcp_setup_id"], Value::Null);
    let (text, _) = t.asks();
    assert!(
        text.starts_with("The MCP server could not be put up: no line\n"),
        "{text}"
    );
}

/// Two chats that pick it in one moment make one: the one that came second goes on with it.
#[test]
fn an_mcp_agent_made_in_the_same_moment_serves_both() {
    let mut t = exposing(None, false);
    who(&mut t, "Expose MCP");
    t.call("reflect", &json!({"tree": ["setup", "lead"]}));
    t.call("update_agent", &json!({"id": "setup"}));
    (t.cfg.mcp, t.cfg.up) = (Some("setup_mcp".into()), true);
    t.call(
        "create_agent",
        &json!({"error": "taken", "reason": "invalid_arg"}),
    );
    assert_eq!(t.asks().1, ["Check", "I do it here"]);
}

/// `I do it here`: the MCP agent goes; not while another chat is in setup, and nothing is done
/// where there is none.
#[test]
fn doing_it_here_takes_the_mcp_agent_away() {
    for (mcp, shared) in [
        (Some("setup_mcp"), false),
        (Some("setup_mcp"), true),
        (None, false),
    ] {
        let mut t = exposing(mcp, shared);
        who(&mut t, "I do it here");
        if mcp.is_some() && !shared {
            t.call("reflect", &json!({"tree": ["setup", "lead", "setup_mcp"]}));
            let gone = t.call("delete_agent", &json!({"deleted": true}));
            assert_eq!(gone["id"], "setup_mcp");
            let empty = t.call("update_agent", &json!({"id": "setup"}));
            assert_eq!(empty["mcp_setup_id"], Value::Null);
        }
        t.call("reflect", &bare());
        t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
        assert_eq!(t.asks().0, "Which provider?");
    }
}

/// Neither an address nor an MCP agent may be offered: the setup begins with the provider.
#[test]
fn nobody_else_can_do_it_without_a_way_in() {
    let mut t = Talk::new();
    t.call("reflect", &bare());
    t.call("reflect", &json!({"bundles": ["ollama_backend"]}));
    assert_eq!(t.asks().0, "Which provider?");
}
