//! THE CHAT'S WEB SIDE: `web_call {payload}`, the one way in from its renderer
//! (`chat_renderer.js`, `ctx.agent.call(payload)` in the page).
//!
//! `payload.type` names what the renderer asks, and the chat answers exactly the types
//! its renderer uses:
//! - [`OWN`]: one of the chat's own verbs, the payload's other fields its arguments,
//!   checked against that verb's declaration as any call is;
//! - [`TO_USER`]: the questions this chat asked the person, which `user` holds. The chat
//!   sends them on AS ITSELF, under its own lines: `inquiries` lists only its own
//!   (`asker` is always this chat), `answer_inquiry {re, answer}` answers one.
//!
//! Any other type is refused ([`unknown_web`]). Everything in one page is trusted (the
//! user's responsibility); the chat itself never answers its own question through here.

use std::sync::Arc;

use fantastic_kernel::declared::web::{unknown_web, WebCall};
use fantastic_kernel::refusal::{refusal_hint, with, BAD_ARG, MISSING_ARG, UNAUTHORIZED};
use fantastic_kernel::verbs::Parse;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};

use crate::declared::chat::Call;

/// The types the renderer asks that are the chat's own verbs. Its `reflect` is not one:
/// the renderer reads the plain `reflect` (`ctx.reflect`, `ctx.agent.reflect`).
pub const OWN: [&str; 6] = ["history", "rows", "status", "send", "stop", "context_clear"];

/// The types the chat sends on to [`PERSON`] as itself.
pub const TO_USER: [&str; 2] = ["inquiries", "answer_inquiry"];

/// The agent that holds the questions asked of the person.
pub const PERSON: &str = "user";

/// Every type the chat answers, for the refusal's hint.
#[must_use]
pub fn known() -> Vec<&'static str> {
    OWN.iter().chain(TO_USER.iter()).copied().collect()
}

/// Where a `web_call` goes: one of the chat's own verbs (the caller answers it as that
/// verb), or answered here (a refusal, or `Null` once a forward deferred the settle).
pub enum Route {
    /// The chat's own verb, its arguments typed.
    Own(Call),
    /// The reply: a refusal, or `Null` (deferred: the forward's settle answers).
    Answered(Value),
}

/// Route one `web_call`. See the module doc.
pub(crate) async fn route(agent_id: &AgentId, call: WebCall, kernel: &Arc<Kernel>) -> Route {
    let ty = call.payload.r#type;
    let mut args = call.payload.rest;
    if OWN.contains(&ty.as_str()) {
        args.insert("type".to_string(), json!(ty));
        return match <Call as Parse>::parse(agent_id.as_str(), &Value::Object(args), &[]) {
            Ok(own) => Route::Own(own),
            Err(refused) => Route::Answered(refused),
        };
    }
    let payload = match ty.as_str() {
        "inquiries" => {
            if let Some(k) = args.keys().next() {
                return Route::Answered(bad_arg(k, "web_call inquiries takes no field: it lists this chat's own questions"));
            }
            json!({"type": "inquiries", "asker": agent_id.as_str()})
        }
        "answer_inquiry" => {
            // the chat's own model never answers the question it asked the person
            if fantastic_kernel::current_origin().is_some_and(|o| o == *agent_id) {
                return Route::Answered(refusal_hint(
                    UNAUTHORIZED,
                    format!("web_call answer_inquiry: {agent_id} cannot answer its own question to the person"),
                    "the person answers it in the chat's view",
                ));
            }
            if let Some(k) = args.keys().find(|k| !matches!(k.as_str(), "re" | "answer")) {
                return Route::Answered(bad_arg(k, "web_call answer_inquiry takes re and answer"));
            }
            for need in ["re", "answer"] {
                if !args.contains_key(need) {
                    let mut r = refusal_hint(
                        MISSING_ARG,
                        format!("web_call answer_inquiry: {need} is required"),
                        "send {type:'answer_inquiry', re, answer}",
                    );
                    with(&mut r, "arg", json!(need));
                    return Route::Answered(r);
                }
            }
            json!({"type": "answer_inquiry", "re": args["re"], "answer": args["answer"]})
        }
        other => return Route::Answered(unknown_web(agent_id.as_str(), other, &known())),
    };
    // SENT ON AS THE CHAT (#795): the forward's settle answers this call; nothing waits
    let settle = crate::steps::deferred(kernel);
    crate::steps::call(kernel, Item::new(AgentId::from(PERSON), payload), settle, |settle, out| async move {
        settle.reply(out.result);
    })
    .await;
    Route::Answered(Value::Null)
}

/// The refusal of a payload field the type does not take.
fn bad_arg(field: &str, hint: &str) -> Value {
    let mut r = refusal_hint(BAD_ARG, format!("web_call: unknown field {field:?}"), hint);
    with(&mut r, "arg", json!(field));
    r
}
