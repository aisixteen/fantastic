//! A thought on the Anthropic wire (#532, #556): a scripted API answers with signed
//! thinking blocks; the paired ai_chat stores each thought whole, and every later
//! request carries the thought marker in its place. No request sends a thinking block,
//! a signature or the thought's text, and each request keeps the bytes of the one before
//! it up to every cache mark and only appends after them.

use super::*;
use std::collections::VecDeque;

/// The answer with no call that ends a run.
const DONE: &str = "finished";

/// The SSE answers of the scripted API, one per POST in order; past the last one each
/// POST is answered with [`DONE`].
struct Turns(std::sync::Mutex<VecDeque<String>>);

impl wiremock::Respond for Turns {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let body = self
            .0
            .lock()
            .expect("turns poisoned")
            .pop_front()
            .unwrap_or_else(|| answer_only(DONE));
        ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
    }
}

/// An answer that opens with a signed thinking block holding `thought`, then `answer`.
fn thought_then(thought: &str, answer: &str) -> String {
    let mut events = vec![start()];
    events.extend(thought_block(0, &[thought]));
    events.extend(text_block(1, answer));
    events.extend(stop("end_turn"));
    sse(&events)
}

/// An answer with no thinking block.
fn answer_only(answer: &str) -> String {
    let mut events = vec![start()];
    events.extend(text_block(0, answer));
    events.extend(stop("end_turn"));
    sse(&events)
}

/// The chat of provider `id`, shown its thoughts (`thinking_display: summarized`), with
/// `chat_extra` on its record, is sent `texts` one at a time while the API answers
/// `answers` in order. Returns the kernel and the body of every POST, in order.
async fn run(
    id: &str,
    chat_extra: Value,
    answers: Vec<String>,
    texts: &[&str],
) -> (TempDir, Arc<Kernel>, Vec<Value>) {
    let srv = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Turns(std::sync::Mutex::new(answers.into())))
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with_store_id(
        &tmp,
        &ep,
        json!({"thinking_display": "summarized"}),
        chat_extra,
        id,
    )
    .await;
    // the model's maximum is taken as read, so no models GET is sent
    let kept = server::kept_key(&AgentId::from(id), &rec(json!({"endpoint": ep})));
    crate::shared(&kernel)
        .budgets
        .lock()
        .expect("budgets poisoned")
        .insert(kept, 64000);
    // the requests are compared one by one: one message is one request
    let chat = fantastic_ai_core::pair_chat(&kernel, &AgentId::from(id)).await;
    fantastic_ai_core::never_ask_again(&kernel, &chat).await;
    for t in texts {
        let r = call(
            &kernel,
            id,
            json!({"type": "send", "text": t, "client_id": "c"}),
        )
        .await;
        assert_eq!(r["accepted"], json!(true), "{r}");
        assert!(
            fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await,
            "the agents never went quiet",
        );
    }
    let posts = srv
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .map(|r| serde_json::from_slice(&r.body).expect("json body"))
        .collect();
    (tmp, kernel, posts)
}

/// The stored assistant rows of provider `id`'s chat, oldest first.
async fn answers(kernel: &Arc<Kernel>, id: &str) -> Vec<Value> {
    let rows = call(kernel, id, json!({"type": "rows"})).await;
    rows["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r["role"] == json!("assistant"))
        .collect()
}

/// The thought marker of the row `id`, as it opens on the wire.
fn marker(id: &Value) -> String {
    format!("<thought id=\"{id}\" tokens=\"")
}

/// A body's text pieces in send order: `(where, text, marked)`. `where` is `system` or the
/// message's index and role. A string `content` is one piece; a block array gives one
/// piece per block, with any `cache_control` taken off its text and kept as `marked`.
fn pieces(body: &Value) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let mut push = |at: String, v: &Value| match v {
        Value::String(s) => out.push((at, s.clone(), false)),
        Value::Array(blocks) => {
            for b in blocks {
                let marked = b.get("cache_control").is_some();
                let mut b = b.clone();
                if let Some(o) = b.as_object_mut() {
                    o.remove("cache_control");
                }
                let text = b["text"]
                    .as_str()
                    .map_or_else(|| b.to_string(), str::to_string);
                out.push((at.clone(), text, marked));
            }
        }
        other => out.push((at, other.to_string(), false)),
    };
    push("system".to_string(), &body["system"]);
    for (i, m) in body["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        push(
            format!("{i}:{}", m["role"].as_str().unwrap_or("")),
            &m["content"],
        );
    }
    out
}

/// A body's messages as `(index and role, the message's whole text)`: its blocks joined.
fn texts(body: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (at, text, _) in pieces(body) {
        match out.last_mut() {
            Some((last, joined)) if *last == at => joined.push_str(&text),
            _ => out.push((at, text)),
        }
    }
    out
}

/// No request sends a thinking or redacted thinking block, the signature, the think
/// markers, or any of the `secrets`.
fn no_thinking_on_the_wire(posts: &[Value], secrets: &[&str]) {
    for (n, b) in posts.iter().enumerate() {
        for m in b["messages"].as_array().cloned().unwrap_or_default() {
            for block in m["content"].as_array().cloned().unwrap_or_default() {
                let kind = block["type"].as_str().unwrap_or("");
                assert!(
                    !matches!(kind, "thinking" | "redacted_thinking"),
                    "request {n} sends a {kind} block: {b}",
                );
            }
        }
        let wire = b.to_string();
        assert!(
            !wire.contains("\"signature\"") && !wire.contains("c2ln"),
            "request {n} sends the signature: {wire}",
        );
        assert!(
            !wire.contains(fantastic_ai::grammar::Grammar::shipped().think_open())
                && !wire.contains(fantastic_ai::grammar::Grammar::shipped().think_close()),
            "request {n} sends think markers: {wire}",
        );
        for s in secrets {
            assert!(
                !wire.contains(s),
                "request {n} sends the thought {s}: {wire}"
            );
        }
    }
}

/// #532, the scripted plug: the API answers with a signed thinking block. Once that pass
/// is answered, the next request carries the thought marker naming the row's id, not the
/// block; the store keeps the thought whole, and `recall` with that id returns it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signed_thought_goes_out_as_its_marker_and_recall_returns_it_whole() {
    const ID: &str = "thought_fold";
    let (_tmp, kernel, posts) = run(
        ID,
        json!({}),
        vec![
            thought_then("SECRET-PLAN-ONE", &format!("Answer one.\n{DONE}")),
            answer_only(DONE),
        ],
        &["first", "second"],
    )
    .await;
    assert_eq!(posts.len(), 2, "{posts:?}");
    let rows = answers(&kernel, ID).await;
    let thought_row = rows
        .iter()
        .find(|r| r["thinking"].is_string())
        .cloned()
        .expect("the answer row");
    assert_eq!(
        thought_row["thinking"],
        json!("SECRET-PLAN-ONE"),
        "the store keeps the thought whole: {rows:?}",
    );
    let row_id = thought_row["id"].clone();
    assert!(row_id.is_i64(), "{thought_row}");

    // the request that produced the thought carries no marker yet
    let first = posts[0].to_string();
    assert!(!first.contains("<thought id="), "{first}");
    // the next request: the answer, then the marker in the user-side message after it
    let next = texts(&posts[1]);
    let at = next
        .iter()
        .position(|(_, t)| t.contains("Answer one."))
        .expect("the answer is sent");
    assert!(next[at].0.ends_with(":assistant"), "{next:?}");
    let after = &next[at + 1];
    assert!(after.0.ends_with(":user"), "{next:?}");
    assert!(
        after.1.starts_with(&marker(&row_id)),
        "the marker opens the next user-side message: {after:?}",
    );
    assert!(
        after.1.contains(&format!(
            "\"type\":\"recall\",\"id\":{row_id}}}"
        )),
        "the marker names the recall that returns the thought: {after:?}"
    );
    no_thinking_on_the_wire(&posts, &["SECRET-PLAN-ONE"]);

    // recall with the marker's id returns the row whole, its thought included
    let r = call(&kernel, ID, json!({"type": "recall", "id": row_id})).await;
    let got = r["messages"].as_array().cloned().unwrap_or_default();
    assert_eq!(got.len(), 1, "{r}");
    assert_eq!(got[0]["thinking"], json!("SECRET-PLAN-ONE"), "{r}");
    assert_eq!(
        got[0]["content"]
            .as_str()
            .map(|c| c.contains("Answer one.")),
        Some(true),
        "{r}"
    );
}

/// #532 with #536, the cache line: under `provider_cache` two passes think. Every request
/// carries a cache mark; each request repeats the one before it piece for piece up to
/// every mark that one carried, and its messages extend the earlier ones byte for byte. A
/// folded thought never edits a sent message: its marker arrives in a new user-side one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folding_a_thought_keeps_every_byte_before_the_cache_mark_and_only_appends() {
    const ID: &str = "thought_cache";
    let (_tmp, kernel, posts) = run(
        ID,
        json!({"caching": "provider_cache"}),
        vec![
            thought_then("SECRET-PLAN-ONE", &format!("Answer one.\n{DONE}")),
            thought_then("SECRET-PLAN-TWO", &format!("Answer two.\n{DONE}")),
            answer_only(DONE),
        ],
        &["first", "second", "third"],
    )
    .await;
    assert_eq!(posts.len(), 3, "{posts:?}");
    no_thinking_on_the_wire(&posts, &["SECRET-PLAN-ONE", "SECRET-PLAN-TWO"]);
    let ids: Vec<Value> = answers(&kernel, ID)
        .await
        .iter()
        .filter(|r| r["thinking"].is_string())
        .map(|r| r["id"].clone())
        .collect();
    assert_eq!(ids.len(), 2, "two thoughts are stored");
    let wire: Vec<String> = posts.iter().map(Value::to_string).collect();
    assert_eq!(
        wire[1].matches("<thought id=").count(),
        1,
        "request 2 holds the first thought"
    );
    assert_eq!(
        wire[2].matches("<thought id=").count(),
        2,
        "request 3 holds both"
    );
    for (n, id) in ids.iter().enumerate() {
        let shown = serde_json::to_string(&marker(id)).unwrap();
        let shown = &shown[1..shown.len() - 1];
        assert!(
            wire[n + 1].contains(shown),
            "request {} carries the marker of row {id}",
            n + 2
        );
    }

    for (n, b) in posts.iter().enumerate() {
        assert!(
            markers(b) >= 1,
            "request {} carries no cache mark: {b}",
            n + 1
        );
    }
    for n in 0..posts.len() - 1 {
        let (a, b) = (pieces(&posts[n]), pieces(&posts[n + 1]));
        for (k, piece) in a.iter().enumerate().filter(|(_, p)| p.2) {
            let before: Vec<_> = a[..=k].iter().map(|(w, t, _)| (w, t)).collect();
            let now: Vec<_> = b.iter().take(k + 1).map(|(w, t, _)| (w, t)).collect();
            assert_eq!(
                now,
                before,
                "request {} changes what request {} sent up to its mark on {piece:?}",
                n + 2,
                n + 1
            );
        }
        let (a, b) = (texts(&posts[n]), texts(&posts[n + 1]));
        assert!(b.len() > a.len(), "request {} appends: {b:?}", n + 2);
        assert_eq!(
            b[..a.len()],
            a[..],
            "request {} extends request {} byte for byte",
            n + 2,
            n + 1,
        );
    }
}
