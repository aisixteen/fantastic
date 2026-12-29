//! kernel/mcp_answers — a chat's question to the person, answered from an MCP client. NO MODEL.
//!
//! Why whole product: the question is asked by a model over HTTP, kept in the chat's history
//! across a restart, read and answered by another process over stdio, and the answer is read
//! back in the model's next request.
//!
//! The product binary runs one chat on a scripted model server (`fantastic canvas`, no
//! browser). The person writes to the chat as the page does; an MCP client (`fantastic mcp`
//! over stdio, attached to that kernel) is the coding CLI beside it. The chat asks two
//! questions with its own `inquiry`, then:
//!
//!   1. NO RIGHT, NO ANSWER: a client whose leg holds `inquiries` alone on the chat reads
//!      both questions; its answer is refused (`not_allowed`), both stay open, the model gets
//!      no request;
//!   2. THE ANSWER: started again with a leg that also holds `send`, the client reads both
//!      questions and answers the second with its `re`. The model's next request holds the
//!      answer as a message from that leg with that `re`, and the chat goes on by it;
//!   3. THAT QUESTION: the second one is closed, the first is still open; the page's answer to
//!      the closed one is refused, and nothing of it is stored (#1436).

use fantastic_e2e::ai::header;
use fantastic_e2e::browser::rig::{chat_pair, Rig, FOLDER};
use fantastic_e2e::fswatch;
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::lines::{call, is_not_allowed};
use fantastic_e2e::mcp::client::Client;
use fantastic_e2e::mcp::{disk, settled_reply, tool_body};
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "mcp_answers",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CHAT: &str = "chat_e357";
/// The MCP client's leg in the blueprint: what the client sends is sent by it.
const LEG: &str = "mcp";
/// What the person writes, and the question it makes the chat ask.
const ASKS: [(&str, &str); 2] = [
    ("paint the door", "Which colour for the door?"),
    ("paint the wall", "Which colour for the wall?"),
];
const ANSWER: &str = "light blue";
/// The same question answered again, on the page.
const LATE: &str = "dark red";
/// The failure guard of one wait.
const BOUND: Duration = Duration::from_secs(30);

/// Who the message `newest` is from and the question it answers, when it answers one.
fn answered(newest: &str) -> Option<(String, u64)> {
    let line = newest.lines().rev().find_map(header::from)?;
    Some((line.from, line.re?))
}

/// The chat's words once it has the answer to question `re`.
fn goes_on(re: u64) -> String {
    format!("Question {re} is answered, so I start with the paint.")
}

/// The scripted model: told to paint, it asks the person; answered, it goes on by the answer.
fn model(req: &Value) -> (String, Plan) {
    let newest = newest_message(req);
    let said = if header::is_reply(&newest) {
        "I wait for the colour.".to_string()
    } else if let Some((_, re)) = answered(&newest) {
        goes_on(re)
    } else if let Some((_, question)) = ASKS.iter().find(|(told, _)| newest.contains(told)) {
        json!({"name": "send", "arguments": {"routing": {"target_id": CHAT}, "type": "inquiry", "text": question}})
            .to_string()
    } else {
        "Nothing to do.".to_string()
    };
    (said, Plan::default())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    rig.make_home()?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(model);
    let mut c = Checks::new();
    let out = steps(&mut rig, &stub, &mut c).await;
    rig.stop().await;
    stub.stop();
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(rig: &mut Rig, stub: &Mock, c: &mut Checks) -> Result<()> {
    // a fresh project, then the chat and its provider as records, the kernel stopped
    rig.start().await?;
    rig.stop().await;
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub",
                      "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let plug = plug.as_object().cloned().unwrap_or_default();
    let (chat, provider) = chat_pair(&plug, CHAT, &Map::new(), None);
    rig.seed_host_agent(FOLDER, &chat)?;
    rig.seed_host_agent(&format!("{FOLDER}/agents/{CHAT}"), &provider)?;
    grant(rig, &["inquiries"])?;
    rig.start().await?;

    // the person writes to the chat, and the chat asks
    let page: &Rig = rig;
    for (n, (told, question)) in ASKS.iter().enumerate() {
        let said = json!({"type": "send", "text": told, "client_id": "page"});
        let r = page.cell_call(CHAT, said).await?;
        let asked = poll(BOUND, Duration::from_millis(100), || async {
            let open = page.cell_call(CHAT, json!({"type": "inquiries"})).await?;
            let now = page.cell_call(CHAT, json!({"type": "status"})).await?;
            let there = open["inquiries"].as_array().map_or(0, Vec::len) == n + 1;
            // each question is two requests: the one that asks, and the one that reads it is asked
            let quiet = stub.passes().len() >= 2 * (n + 1) && !truthy(&now["generating"]);
            Ok((there && quiet).then_some(()))
        })
        .await?;
        if !c.need(
            asked.is_some(),
            format!(
                "told to {told:?}, the chat asks {question:?}: {}",
                short(&r, 200)
            ),
        ) {
            return Ok(());
        }
    }

    no_right(rig, stub, c).await?;
    rig.stop().await;
    grant(rig, &["inquiries", "send"])?;
    rig.start().await?;
    the_answer(rig, stub, c).await
}

/// The client's leg holds `verbs` on the chat, beside the lines it was seeded with (the host stopped).
fn grant(rig: &Rig, verbs: &[&str]) -> Result<()> {
    let record = rig
        .state()
        .join("agents/web/agents")
        .join(LEG)
        .join("agent.yaml");
    let mut can = disk::read_yaml(&record)?["can"].clone();
    can[CHAT] = call(verbs);
    rig.patch_host_agent(LEG, &json!({"can": can}))
}

/// A coding CLI's session: `fantastic mcp` in the project, attached to the running kernel.
async fn connect(rig: &Rig) -> Result<Client> {
    let mut client = Client::spawn(&rig.binary, &[], &rig.proj, &rig.home)?;
    let hello = json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "e357", "version": "1"}});
    client.call("initialize", Some(hello)).await?;
    client.notify("notifications/initialized", None).await?;
    Ok(client)
}

/// The client's `send` of one call to the chat: the call's own result.
async fn ask(client: &mut Client, payload: Value) -> Result<Value> {
    let items = json!({"items": [{"target": CHAT, "payload": payload}]});
    let reply = client
        .call(
            "tools/call",
            Some(json!({"name": "send", "arguments": items})),
        )
        .await?;
    let (reply, bad) = settled_reply(client, "send", reply).await?;
    let (text, body, _) = tool_body(&reply);
    match body.filter(|_| bad.is_empty()) {
        Some(rows) => Ok(rows[0]["result"].clone()),
        None => Err(format!("the MCP call has no outcome: {text} {bad:?}").into()),
    }
}

/// The chat's open questions as the client reads them: `(re, text)`, oldest first.
async fn questions(client: &mut Client) -> Result<Vec<(Value, String)>> {
    let r = ask(client, json!({"type": "inquiries"})).await?;
    let open = r["inquiries"].as_array().cloned().unwrap_or_default();
    Ok(open
        .iter()
        .map(|q| {
            (
                q["re"].clone(),
                q["text"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect())
}

fn texts(open: &[(Value, String)]) -> Vec<&str> {
    open.iter().map(|(_, text)| text.as_str()).collect()
}

// 1 · a client that may read the questions and not answer them
async fn no_right(rig: &Rig, stub: &Mock, c: &mut Checks) -> Result<()> {
    let mut client = connect(rig).await?;
    let open = questions(&mut client).await?;
    c.need(
        texts(&open) == ASKS.map(|(_, q)| q),
        format!("the client reads both questions: {open:?}"),
    );
    let before = stub.passes().len();
    let re = open.last().map_or(Value::Null, |(re, _)| re.clone());
    let answer = json!({"type": "send", "text": ANSWER, "client_id": "cli", "re": re});
    let got = ask(&mut client, answer).await?;
    c.need(
        is_not_allowed(&got, "send"),
        format!(
            "without the right its answer is refused: {}",
            short(&got, 200)
        ),
    );
    let still = questions(&mut client).await?;
    c.need(
        still == open,
        format!("both questions stay open: {still:?}"),
    );
    c.need(
        stub.passes().len() == before,
        "and the model gets no request",
    );
    client.close(BOUND).await;
    Ok(())
}

// 2, 3 · a client that may answer
async fn the_answer(rig: &Rig, stub: &Mock, c: &mut Checks) -> Result<()> {
    let mut client = connect(rig).await?;
    let open = questions(&mut client).await?;
    let (Some((first, _)), Some((second, _))) = (open.first(), open.get(1)) else {
        c.need(
            false,
            format!("both questions are open after the restart: {open:?}"),
        );
        return Ok(());
    };
    let before = stub.passes().len();
    let answer = json!({"type": "send", "text": ANSWER, "client_id": "cli", "re": second});
    let got = ask(&mut client, answer).await?;
    c.need(
        got["accepted"] == true,
        format!("the client's answer is taken: {}", short(&got, 200)),
    );

    // the newest message of the first request that holds the answer there
    let got_it = |m: &Mock| {
        let new = m.passes().split_off(before);
        new.iter()
            .map(|p| newest_message(&p.body_or_empty()))
            .find(|newest| newest.contains(ANSWER))
    };
    stub.until(|m| got_it(m).is_some(), BOUND).await;
    let newest = got_it(stub).unwrap_or_default();
    c.need(
        answered(&newest).is_some_and(|(from, re)| from == LEG && Some(re) == second.as_u64()),
        format!(
            "the model gets the answer from the client's leg, under question {second}: {newest:?}"
        ),
    );
    // the chat's next line is stored: the store's own file events end the wait
    let state = rig.state();
    let line = goes_on(second.as_u64().unwrap_or_default());
    let stored = || disk::rows_text(&state).is_ok_and(|rows| rows.contains(&line));
    let on = fswatch::until(&state, stored, BOUND.as_secs_f64()).await;
    c.need(on, format!("the chat goes on by it: {line:?}"));

    let left = questions(&mut client).await?;
    c.need(
        left.iter().map(|(re, _)| re).eq([first]) && texts(&left) == [ASKS[0].1],
        format!("that question is closed, the other still open: {left:?}"),
    );
    // the person answers the same question on the page, too late
    let late = json!({"type": "send", "text": LATE, "client_id": "page", "re": second});
    let got = rig.cell_call(CHAT, late).await?;
    c.need(
        got["reason"] == "not_found" && got["arg"] == "re",
        format!("a second answer is refused: {}", short(&got, 200)),
    );
    c.need(
        disk::rows_text(&rig.state()).is_ok_and(|rows| !rows.contains(LATE)),
        "and the chat does not hold it",
    );
    client.close(BOUND).await;
    Ok(())
}
