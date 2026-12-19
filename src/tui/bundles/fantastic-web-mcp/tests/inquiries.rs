//! A CHAT'S QUESTION ANSWERED FROM AN MCP CLIENT (#307, re-pointed by #1260/#1270), against
//! a real kernel.
//!
//! The leg holds no question: a chat asks with its own `inquiry` and keeps it in its own
//! history (`fantastic-ai`, `tests_asked.rs`). The person driving the kernel from an MCP
//! client answers IN THE CHAT: a `send` carrying the question's `re`, handed in through the
//! leg's `inbound_send`. What the leg owes the answer is checked here: it reaches the chat
//! as the LEG (a sender other than the chat, which is what lets the chat close the
//! question), with its `re` and text intact. The only fake is the chat, a test bundle that
//! records every message and who sent it.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    bundle::{BundleError, Handler},
    AgentId, BundleRegistry, Item, Kernel, Reply,
};
use fantastic_web_mcp::{WebMcpBundle, HANDLER_MODULE};
use serde_json::{json, Value};

fantastic_kernel::stand_in_verbs!(chat_verbs {
    Send "send" { text: String, client_id: String, re: i64 },
    Got "got" {},
});

/// Records every message it is sent, with its sender.
#[derive(Default)]
struct Chat {
    got: Mutex<Vec<Value>>,
}

#[async_trait]
impl Handler for Chat {
    type Call = chat_verbs::Call;
    fn name(&self) -> &str {
        "chat"
    }
    fn man(&self) -> &'static str {
        "A test stand-in for a chat: it records what it is sent and by whom."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        chat_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            chat_verbs::Call::Send(m) => {
                let from = fantastic_kernel::current_origin().map(|s| s.as_str().to_string());
                self.got
                    .lock()
                    .unwrap()
                    .push(json!({"text": m.text, "re": m.re, "from": from}));
                Ok(Some(json!({"accepted": true})))
            }
            chat_verbs::Call::Got(_) => Ok(Some(json!({"got": self.got.lock().unwrap().clone()}))),
            chat_verbs::Call::Reflect(_) => {
                Ok(Some(json!({"id": id.as_str(), "sentence": "a chat"})))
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

/// A kernel with the leg `mcp` (holding `can` on the chat) and the chat `c1`.
async fn setup(can: Value) -> Arc<Kernel> {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, WebMcpBundle);
    reg.register("chat.tools", Chat::default());
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().expect("root").id.0.clone();
    for p in [
        json!({"type": "create_agent", "parent_id": root, "id": "c1", "handler_module": "chat.tools"}),
        json!({"type": "create_agent", "parent_id": root, "id": "mcp", "handler_module": HANDLER_MODULE, "can": can}),
    ] {
        let r = op(&k, &root, p.clone()).await;
        assert!(r.get("error").is_none(), "{p}: {r}");
    }
    k
}

/// The client's answer to question `re` of `c1`, handed in through the leg.
async fn answer(k: &Arc<Kernel>, re: i64) -> Value {
    op(
        k,
        "mcp",
        json!({"type": "inbound_send", "items": [{"target": "c1",
            "payload": {"type": "send", "text": "ship it", "client_id": "mcp-client", "re": re}}]}),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_from_the_mcp_client_reaches_the_chat_as_the_leg_with_its_re() {
    let k = setup(json!({"c1": {"call": ["send", "got"]}})).await;
    let r = answer(&k, 7).await;
    assert_eq!(r["outcomes"][0]["status"], "completed", "{r}");
    let got = op(&k, "c1", json!({"type": "got"})).await;
    assert_eq!(
        got["got"],
        json!([{"text": "ship it", "re": 7, "from": "mcp"}]),
        "the chat hears the leg, not the operator and not itself: {got}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_leg_with_no_line_on_the_chat_cannot_answer_it() {
    let k = setup(json!({})).await;
    let r = answer(&k, 7).await;
    assert!(
        r["outcomes"][0]["result"].get("error").is_some(),
        "no line, no answer: {r}"
    );
    let got = op(&k, "c1", json!({"type": "got"})).await;
    assert_eq!(got["got"], json!([]), "{got}");
}
