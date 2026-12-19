//! E304 chat_cost (#970): the chat view shows a small cost under each assistant bubble and the
//! chat's running total in its head, both from the row event's `attributes.cost`; the total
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
//! d) a chat on a provider with no `prices` answers and shows no cost at all.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{Mock, Plan, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "chat_cost", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const PRICED: &str = "chat_e304";
const UNPRICED: &str = "chat_e304u";
const PROMPT: u64 = 2000;
const COMPLETION: u64 = 500;
/// USD per million tokens, input and output alike.
const PRICE: f64 = 1000.0;
/// One pass at `PRICE`: (2000 + 500) × 1000 / 1e6.
const PASS_USD: f64 = 2.5;
const ANSWER: &str = "Noted.";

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

async fn make(rig: &Rig, pg: &Page, stub: &Mock, id: &str, x: i64, prices: Option<Value>) -> Result<()> {
    let mut record = json!({"id": id, "handler_module": "anthropic_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768});
    if let Some(p) = prices {
        record["prices"] = p;
    }
    let made = rig.page_call(CANVAS, CANVAS, json!({"type": "create", "record": record, "meta": {"x": x, "y": 200, "w": 440, "h": 520}})).await?;
    let ui = Ui::new(pg);
    let chat = ui.chat_of(id);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view {id} never drew: {made}").into());
    }
    Ok(())
}

async fn drive(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    make(rig, pg, stub, PRICED, 300, Some(json!({"stub": {"input": PRICE, "output": PRICE}}))).await?;
    make(rig, pg, stub, UNPRICED, 800, None).await?;
    let ui = Ui::new(pg);
    let priced = ui.chat_of(PRICED);

    let before = priced.cost().await?;
    info.insert("before".into(), before.clone());
    r.set("a) before any pass the head shows no total", before["head"].as_str() == Some("") && passes(&before).is_empty());

    priced.say("first").await?;
    let one = until(pg, PRICED, |v| answers(v) >= 1 && usd(v["head"].as_str().unwrap_or("")).is_some(), 30.0).await?;
    info.insert("after_one".into(), one.clone());
    let head1 = usd(one["head"].as_str().unwrap_or(""));
    let p1 = passes(&one);
    r.set("b) after the first pass: one bubble cost and the head total, both the pass's price", p1.len() == 1 && near(p1[0], PASS_USD) && near(head1, PASS_USD));

    priced.say("second").await?;
    let two = until(pg, PRICED, |v| answers(v) >= 2 && passes(v).len() >= 2 && usd(v["head"].as_str().unwrap_or("")) != head1, 30.0).await?;
    info.insert("after_two".into(), two.clone());
    let head2 = usd(two["head"].as_str().unwrap_or(""));
    let p2 = passes(&two);
    let sum: Option<f64> = p2.iter().copied().sum();
    r.set("c) after the second pass: two bubble costs, the head total moved to their sum", p2.len() == 2 && sum.is_some_and(|s| near(head2, s) && near(Some(s), 2.0 * PASS_USD)) && head2 > head1);

    let unpriced = ui.chat_of(UNPRICED);
    unpriced.say("first").await?;
    let u = until(pg, UNPRICED, |v| answers(v) >= 1, 30.0).await?;
    info.insert("unpriced".into(), u.clone());
    r.set("d) a chat with no prices answers and shows no cost, never $0", answers(&u) >= 1 && u["head"].as_str() == Some("") && passes(&u).is_empty());
    r.set("e) the stub answered every pass", stub.pass_count() >= 3);
    Ok(())
}

async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.init(&[], &[], false).await?;
    let rp = rig.page(1600, 1000, &[]).await?;
    let res = drive(rig, stub, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["anthropic"], None).await?;
    let stub = Mock::anthropic("stub").await?;
    stub.set_script(|_| (format!("{ANSWER} {DONE}"), Plan::default()));
    stub.set_prompt_tokens(PROMPT).set_completion_tokens(Some(COMPLETION));
    rig.make_home(Some(&json!({"handler_module": "anthropic_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768})), "plug")?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    stub.write_requests(&rig.art.join("stub").join("stub"))?;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 4000))
}
