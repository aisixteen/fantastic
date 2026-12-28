//! E350 chat_cut_answer (#1320): an answer cut at the output limit with nothing dispatched ends
//! the pass failed, and the chat view shows what the model had written above the error, live and
//! after the page is loaded again.
//!
//! Why whole product: the vLLM stream stub ends the answer with `finish_reason: length`, the
//! provider fails the pass and hands the text over, the chat stores it as an attempt row before
//! the error row, and the canvas page draws both in a real browser; both are read from the drawn
//! DOM.
//!
//! a) the words the model had written show as the agent's bubble;
//! b) the error naming the cut shows after it;
//! c) the model was asked once: nothing asks the answer again;
//! d) the page loaded again draws the same two, in the same order.
//!
//! Runs as a case of E280's group (#925): [`chats`] is seeded at the group's launch, and [`case`]
//! plays on that host with its own stub, its chat the only cell shown; every check is named `E350: <its name>`.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{vllm, Mock, Plan};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const CHAT: &str = "chat_e350";
/// What the model had written when its output stopped at the limit: words, no call.
const WORDS: &str = "I will now write the file and";
/// The provider's output limit, named by its error.
const LIMIT: u64 = 4096;

/// Where the words and the error naming the cut stand among the drawn bubbles.
fn places(seq: &[(String, String)]) -> (Option<usize>, Option<usize>) {
    let cut = format!("cut at max_tokens={LIMIT}");
    (
        seq.iter()
            .position(|(role, text)| role == "assistant" && text.contains(WORDS)),
        seq.iter().position(|(_, text)| text.contains(&cut)),
    )
}

/// The chat's bubbles once the words and the error are both drawn, read at each change of the page for `secs`.
async fn both(pg: &Page, secs: f64) -> Result<Vec<(String, String)>> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    let got = std::sync::Mutex::new(Vec::new());
    ui.until(secs, || async {
        let now = chat.sequence().await?;
        let (words, error) = places(&now);
        *got.lock().expect("lock") = now;
        Ok(words.is_some() && error.is_some())
    })
    .await?;
    Ok(got.into_inner().expect("lock"))
}

/// The chat as a record the group's launch seeds, its provider at the stub, at its cell.
pub fn chats(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": LIMIT, "kv_slots": 4, "kv_overflow": "evict"});
    chat_cells(&plug, &[(CHAT, [300, 200, 440, 520])])
}

async fn drive(
    stub: &Mock,
    url: &str,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view {CHAT} never drew").into());
    }
    chat.say("go").await?;
    let live = both(pg, 30.0).await?;
    info.insert("E350: live".into(), json!(live));
    let (words, error) = places(&live);
    r.set(
        "E350: a) the words the model had written show as the agent's bubble",
        words.is_some(),
    );
    r.set(
        "E350: b) the error naming the cut shows after them",
        matches!((words, error), (Some(w), Some(e)) if w < e),
    );
    r.set(
        "E350: c) the model was asked once: the cut answer is not asked again",
        stub.pass_count() == 1,
    );

    pg.open(url).await?;
    let again = if chat.wait_drawn(30.0).await? {
        both(pg, 30.0).await?
    } else {
        Vec::new()
    };
    info.insert("E350: reloaded".into(), json!(again));
    let (words, error) = places(&again);
    r.set(
        "E350: d) the page loaded again draws the words and, after them, the error",
        matches!((words, error), (Some(w), Some(e)) if w < e),
    );
    Ok(())
}

/// The case on the group's host: its chat seeded at launch and the only cell shown; its page
/// closed with the origin's storage cleared.
pub async fn case(
    rig: &mut Rig,
    stub: &Mock,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    stub.set_script(|_| (format!("{}{WORDS}", vllm::CUT), Plan::default()));
    let url = rig.url.clone();
    let rp = rig.page(1600, 1000, &[]).await?;
    let res = drive(stub, &url, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}
