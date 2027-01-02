//! E304 chat_cost (#970): the chat view shows a small cost under each assistant bubble and on
//! each run of tool calls, and the chat's running total in its head, both from the row event's `attributes.cost`; the total
//! moves as passes end. A chat whose provider has no `prices` shows nothing (never $0).
//!
//! Why whole product: the Anthropic stream stub reports the usage, the provider record holds the
//! prices, the chat prices each pass and the canvas page draws it in a real browser; the cost is
//! read from the drawn DOM.
//!
//! Every pass reports `PROMPT` input and `COMPLETION` output tokens; at `PRICE` USD per million
//! for both, a pass costs `PASS_USD`.
//! a) before any pass the priced chat's head shows no total;
//! b) after the first pass: one bubble cost and a head total, both `PASS_USD`;
//! c) after the second pass: two bubble costs, and the head total moved to their sum;
//! c2) after an answer that is only a tool call and the answer to its reply: the run of the call
//!    and the bubble each carry `PASS_USD`, and the head total is the sum of all;
//! c3) the line under the conversation names the backend and the model and shows the context in use
//!    of its limit and the tokens used; of the cache it says nothing while the backend does not;
//! c4) after an answer whose request the backend's cache served in part, the line shows the share of all input;
//! d) a chat on a provider with no `prices` answers and shows no cost at all.
//!
//! Runs as a case of E280's group (#925): [`chats`] is seeded at the group's launch, and [`case`]
//! plays on that host with its own stub, its two chats the only cells shown; every check is named `E304: <its name>`.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const PRICED: &str = "chat_e304";
const UNPRICED: &str = "chat_e304u";
const PROMPT: u64 = 2000;
const COMPLETION: u64 = 500;
/// USD per million tokens, input and output alike.
const PRICE: f64 = 1000.0;
/// One pass at `PRICE`: (2000 + 500) × 1000 / 1e6.
const PASS_USD: f64 = 2.5;
const ANSWER: &str = "Noted.";
/// The message answered with a tool call and no words.
const ONLY_CALL: &str = "only-a-call";
/// The message whose request the stub's cache serves in part, and that part.
const CACHED: &str = "from-the-cache";
const CACHE_READ: u64 = 1000;

/// `$2.50` → 2.5; `None` for anything else (an empty head included).
fn usd(s: &str) -> Option<f64> {
    s.trim().strip_prefix('$')?.parse().ok()
}

fn near(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 0.005)
}

/// The chat's cost and its agent bubbles, once `pred` holds, read at each change of the page for `secs`.
async fn until(pg: &Page, id: &str, pred: impl Fn(&Value) -> bool, secs: f64) -> Result<Value> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(id);
    let got = std::sync::Mutex::new(json!({}));
    ui.until(secs, || async {
        let cost = chat.cost().await?;
        let rows = chat.rows().await?;
        let now = json!({"head": cost["head"], "passes": cost["passes"], "agent": rows["agent"]});
        let hit = pred(&now);
        *got.lock().expect("lock") = now;
        Ok(hit)
    })
    .await?;
    Ok(got.into_inner().expect("lock"))
}

fn answers(v: &Value) -> usize {
    v["agent"].as_array().map_or(0, |a| a.iter().filter(|m| m.as_str().is_some_and(|t| t.contains(ANSWER))).count())
}

fn passes(v: &Value) -> Vec<Option<f64>> {
    v["passes"].as_array().map_or(Vec::new(), |a| a.iter().map(|p| usd(p.as_str().unwrap_or(""))).collect())
}

/// The chats as records the group's launch seeds: each with its provider at the stub, the priced
/// one's provider naming `prices`, at its cell.
pub fn chats(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "anthropic_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768});
    let mut priced = plug.clone();
    priced["prices"] = json!({"stub": {"input": PRICE, "output": PRICE}});
    let (mut cells, mut agents) = chat_cells(&priced, &[(PRICED, [300, 200, 440, 520])]);
    let (c, a) = chat_cells(&plug, &[(UNPRICED, [800, 200, 440, 520])]);
    cells.extend(c);
    agents.extend(a);
    // one message is one request here: no question about an answer with no call (#1527)
    for c in &mut cells {
        c["empty_retries"] = json!(0);
    }
    (cells, agents)
}

async fn drawn(pg: &Page, id: &str) -> Result<()> {
    if !Ui::new(pg).chat_of(id).wait_drawn(30.0).await? {
        return Err(format!("the chat view {id} never drew").into());
    }
    Ok(())
}

async fn drive(stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    drawn(pg, PRICED).await?;
    drawn(pg, UNPRICED).await?;
    let ui = Ui::new(pg);
    let priced = ui.chat_of(PRICED);

    let before = priced.cost().await?;
    info.insert("E304: before".into(), before.clone());
    r.set("E304: a) before any pass the head shows no total", before["head"].as_str() == Some("") && passes(&before).is_empty());

    priced.say("first").await?;
    let one = until(pg, PRICED, |v| answers(v) >= 1 && usd(v["head"].as_str().unwrap_or("")).is_some(), 30.0).await?;
    info.insert("E304: after_one".into(), one.clone());
    let head1 = usd(one["head"].as_str().unwrap_or(""));
    let p1 = passes(&one);
    r.set("E304: b) after the first pass: one bubble cost and the head total, both the pass's price", p1.len() == 1 && near(p1[0], PASS_USD) && near(head1, PASS_USD));

    priced.say("second").await?;
    let two = until(pg, PRICED, |v| answers(v) >= 2 && passes(v).len() >= 2 && usd(v["head"].as_str().unwrap_or("")) != head1, 30.0).await?;
    info.insert("E304: after_two".into(), two.clone());
    let head2 = usd(two["head"].as_str().unwrap_or(""));
    let p2 = passes(&two);
    let sum: Option<f64> = p2.iter().copied().sum();
    r.set("E304: c) after the second pass: two bubble costs, the head total moved to their sum", p2.len() == 2 && sum.is_some_and(|s| near(head2, s) && near(Some(s), 2.0 * PASS_USD)) && head2 > head1);

    priced.say(ONLY_CALL).await?;
    let call = until(pg, PRICED, |v| answers(v) >= 3 && passes(v).len() >= 4 && near(usd(v["head"].as_str().unwrap_or("")), 4.0 * PASS_USD), 30.0).await?;
    info.insert("E304: after_call".into(), call.clone());
    let p3 = passes(&call);
    r.set(
        "E304: c2) an answer that is only a tool call shows its cost on the run of calls, and the head total is the sum",
        answers(&call) == 3 && p3.len() == 4 && p3.iter().all(|p| near(*p, PASS_USD)) && near(usd(call["head"].as_str().unwrap_or("")), 4.0 * PASS_USD),
    );

    let about = priced.about().await?;
    info.insert("E304: about".into(), about.clone());
    r.set(
        "E304: c3) the line under the conversation: backend, model, context, tokens, and no cache the backend did not name",
        about == json!({"backend": "anthropic", "model": "stub", "context": "context 2k of 33k", "tokens": "10k tokens"}),
    );
    priced.say(CACHED).await?;
    // 1000 of the 11000 input tokens of five requests
    let want = json!({"backend": "anthropic", "model": "stub", "context": "context 3k of 33k", "tokens": "14k tokens", "cache": "cache 9%"});
    let shared = ui.until(30.0, || async { Ok(priced.about().await? == want) }).await?;
    info.insert("E304: cached".into(), priced.about().await?);
    r.set("E304: c4) a request the backend's cache served in part: its share of all input", shared);

    let unpriced = ui.chat_of(UNPRICED);
    unpriced.say("first").await?;
    let u = until(pg, UNPRICED, |v| answers(v) >= 1, 30.0).await?;
    info.insert("E304: unpriced".into(), u.clone());
    r.set("E304: d) a chat with no prices answers and shows no cost, never $0", answers(&u) >= 1 && u["head"].as_str() == Some("") && passes(&u).is_empty());
    r.set("E304: e) the stub answered every pass", stub.pass_count() >= 5);
    Ok(())
}

/// The case on the group's host: its chats seeded at launch and the only cells shown; its page
/// closed with the origin's storage cleared.
pub async fn case(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    stub.set_script(|req| {
        if newest_message(req).contains(ONLY_CALL) {
            return (send_text(PRICED, &json!({"type": "status"})), Plan::default());
        }
        let cached = if newest_message(req).contains(CACHED) { CACHE_READ } else { 0 };
        (format!("{ANSWER}"), Plan { cached, ..Plan::default() })
    });
    stub.set_prompt_tokens(PROMPT).set_completion_tokens(Some(COMPLETION));
    let rp = rig.page(1700, 1000, &[]).await?;
    let res = drive(stub, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}
