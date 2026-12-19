//! AN INQUIRY TO THE HUMAN ON THE MCP LEG (#307), against a real kernel.
//!
//! An agent that cannot proceed without a decision asks the person who drives the
//! kernel over the CLI/MCP leg. The leg accepts it, holds it on its record, lists it,
//! and the answer goes back to the asker under the inquiry's pid. The only fake is the
//! asker, a test bundle that asks and records what it is sent.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    bundle::{BundleError, Handler},
    AgentId, BundleRegistry, Item, Kernel, Reply,
};
use fantastic_web_mcp::{WebMcpBundle, HANDLER_MODULE};
use serde_json::{json, Value};

fantastic_kernel::stand_in_verbs!(asker_verbs {
    Ask "ask" { text: String },
    Send "send" { text: String, client_id: String },
    Got "got" {},
});

/// Asks the leg an inquiry on request, and records every message it is sent.
#[derive(Default)]
struct Asker {
    got: Mutex<Vec<String>>,
}

#[async_trait]
impl Handler for Asker {
    type Call = asker_verbs::Call;
    fn name(&self) -> &str {
        "asker"
    }
    fn man(&self) -> &'static str {
        "A test stand-in that asks the leg and records what it is sent."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        asker_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            asker_verbs::Call::Ask(a) => {
                let ask = json!({"type": "inquiry", "text": a.text, "request_id": "r1", "reply_client_id": id.as_str()});
                let out = fantastic_kernel::test_support::send_settled(
                    &Arc::clone(k),
                    vec![Item::new(AgentId::from("mcp"), ask)],
                )
                .await
                .remove(0);
                Ok(Some(out.result))
            }
            asker_verbs::Call::Send(m) => {
                self.got.lock().unwrap().push(m.text);
                Ok(Some(json!({"ok": true})))
            }
            asker_verbs::Call::Got(_) => Ok(Some(json!({"got": self.got.lock().unwrap().clone()}))),
            asker_verbs::Call::Reflect(_) => {
                Ok(Some(json!({"id": id.as_str(), "sentence": "an asker"})))
            }
        }
    }
}

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    // a send outside every dispatch is the operator's
    fantastic_kernel::test_support::send_settled(
        &Arc::clone(k),
        vec![Item::new(AgentId::from(target), payload)],
    )
    .await
    .remove(0)
    .result
}

/// A kernel with the leg `mcp` (its record may already carry `open`) and an `asker`.
async fn setup(open: Option<Value>) -> Arc<Kernel> {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, WebMcpBundle);
    reg.register("asker.tools", Asker::default());
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().expect("root").id.0.clone();
    let r = op(
        &k,
        &root,
        json!({"type": "create_agent", "parent_id": root, "id": "asker",
        "handler_module": "asker.tools", "can": {"mcp": {"call": ["*"]}}}),
    )
    .await;
    assert!(r.get("error").is_none(), "create asker: {r}");
    let mut mcp = json!({"type": "create_agent", "parent_id": root, "id": "mcp",
        "handler_module": HANDLER_MODULE, "can": {"asker": {"call": ["*"]}}});
    if let Some(o) = open {
        mcp["open_inquiries"] = o;
    }
    let r = op(&k, &root, mcp).await;
    assert!(r.get("error").is_none(), "create mcp: {r}");
    k
}

async fn ask(k: &Arc<Kernel>, text: &str) -> Value {
    op(k, "asker", json!({"type": "ask", "text": text})).await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inquiry_to_the_mcp_leg_is_accepted_and_listed() {
    let k = setup(None).await;
    let r = ask(&k, "ship?").await;
    assert!(r.get("error").is_none(), "the leg refused the inquiry: {r}");
    assert_eq!(r["accepted"], true, "{r}");
    let re = r["re"].as_u64().expect("an inquiry pid");
    assert_eq!(r["request_id"], "r1");

    let l = op(&k, "mcp", json!({"type": "inquiries"})).await;
    let rows = l["inquiries"].as_array().expect("a list");
    assert_eq!(rows.len(), 1, "{l}");
    assert_eq!(rows[0]["re"].as_u64(), Some(re));
    assert_eq!(rows[0]["asker"], "asker");
    assert_eq!(rows[0]["text"], "ship?");
    assert_eq!(rows[0]["request_id"], "r1");

    let none = op(
        &k,
        "mcp",
        json!({"type": "inquiries", "asker": "someone_else"}),
    )
    .await;
    assert_eq!(
        none["inquiries"],
        json!([]),
        "a named asker lists only its own"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn answering_it_reaches_the_asker_under_its_pid() {
    let k = setup(None).await;
    let re = ask(&k, "ship?").await["re"]
        .as_u64()
        .expect("an inquiry pid");

    let r = op(
        &k,
        "mcp",
        json!({"type": "answer_inquiry", "re": re, "answer": "ship it"}),
    )
    .await;
    assert_eq!(r["answered"].as_u64(), Some(re), "{r}");
    assert_eq!(r["asker"], "asker");

    let got = op(&k, "asker", json!({"type": "got"})).await;
    let msgs = got["got"].as_array().expect("messages");
    assert_eq!(msgs.len(), 1, "{got}");
    let m = msgs[0].as_str().unwrap();
    assert!(
        m.starts_with(&format!("[reply to {re} · mcp inquiry]")),
        "{m}"
    );
    assert!(
        m.contains(r#""answer":"ship it""#) && m.contains(r#""request_id":"r1""#),
        "{m}"
    );

    let l = op(&k, "mcp", json!({"type": "inquiries"})).await;
    assert_eq!(l["inquiries"], json!([]), "an answered inquiry is closed");
    let again = op(
        &k,
        "mcp",
        json!({"type": "answer_inquiry", "re": re, "answer": "twice"}),
    )
    .await;
    assert_eq!(again["reason"], "not_found", "{again}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_inquiry_survives_a_restart() {
    let a = setup(None).await;
    let re = ask(&a, "ship?").await["re"]
        .as_u64()
        .expect("an inquiry pid");
    // what the record writer persists: the open list is ON THE LEG'S RECORD
    let held = {
        let e = a.resolve_target("mcp").expect("the leg");
        let m = e.record().meta.clone();
        m.get("open_inquiries")
            .cloned()
            .expect("the inquiry is on the record")
    };
    assert_eq!(held.as_array().map(Vec::len), Some(1), "{held}");

    // the next start: a fresh kernel whose leg record carries what was written
    let b = setup(Some(held)).await;
    let l = op(&b, "mcp", json!({"type": "inquiries"})).await;
    assert_eq!(l["inquiries"][0]["re"].as_u64(), Some(re), "{l}");
    let r = op(
        &b,
        "mcp",
        json!({"type": "answer_inquiry", "re": re, "answer": "yes"}),
    )
    .await;
    assert_eq!(r["answered"].as_u64(), Some(re), "{r}");
    let got = op(&b, "asker", json!({"type": "got"})).await;
    assert!(
        got["got"][0]
            .as_str()
            .unwrap()
            .contains(r#""answer":"yes""#),
        "{got}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inquiry_without_text_is_refused() {
    let k = setup(None).await;
    let r = ask(&k, "  ").await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "text");
    let l = op(&k, "mcp", json!({"type": "inquiries"})).await;
    assert_eq!(l["inquiries"], json!([]));
}

/// THE HOLDER PUBLISHES WHAT CHANGED: an inquiry opened and closed is an event on the
/// holder's own inbox and on the asker's, so a view watching either re-reads
/// `inquiries` on it and never polls.
#[tokio::test(flavor = "multi_thread")]
async fn opening_and_closing_an_inquiry_is_published_on_the_holder_and_the_asker() {
    let k = setup(None).await;
    let (mut on_mcp, mut on_asker) = (
        k.ensure_inbox(&AgentId::from("w_mcp")),
        k.ensure_inbox(&AgentId::from("w_asker")),
    );
    // operator watches (outside every dispatch): the watchers stand in for two views
    assert!(fantastic_kernel::send::as_operator(
        k.watch(&AgentId::from("mcp"), AgentId::from("w_mcp"))
    )
    .await
    .is_none());
    assert!(fantastic_kernel::send::as_operator(
        k.watch(&AgentId::from("asker"), AgentId::from("w_asker"))
    )
    .await
    .is_none());
    let re = ask(&k, "ship?").await["re"]
        .as_u64()
        .expect("an inquiry pid");
    let r = op(
        &k,
        "mcp",
        json!({"type": "answer_inquiry", "re": re, "answer": "yes"}),
    )
    .await;
    assert_eq!(r["answered"].as_u64(), Some(re), "{r}");

    async fn events(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(Some(it)) =
            tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await
        {
            let t = it.payload["type"].as_str().unwrap_or("");
            if t.starts_with("inquiry_") {
                out.push(Value::clone(&it.payload));
            }
        }
        out
    }
    for (who, rx) in [("mcp", &mut on_mcp), ("asker", &mut on_asker)] {
        let got = events(rx).await;
        let kinds: Vec<&str> = got.iter().filter_map(|e| e["type"].as_str()).collect();
        assert_eq!(
            kinds,
            ["inquiry_opened", "inquiry_closed"],
            "on {who}'s inbox: {got:?}"
        );
        for e in &got {
            assert_eq!(e["re"].as_u64(), Some(re), "{e}");
            assert_eq!(
                (e["asker"].as_str(), e["holder"].as_str()),
                (Some("asker"), Some("mcp")),
                "{e}"
            );
        }
    }
}
