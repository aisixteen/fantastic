//! E63 prompt_file — `prompt.md` in the `prompt_file` view's bridge's folder (`store`,
//! rooted at the state folder: `.fantastic/prompt.md`), the project's system block:
//!
//! a) a fresh project SEEDS it with ai_core's default block as placeholders
//!    (`{self}`, `{howto}`) and the CLI's building rules — so the first
//!    pass's system block is the default one (who it is, the tree, the how-tos)
//!    and the rules;
//! b) a canvas AI, seeded as its records (the chat and its provider), names it
//!    (`file_bridge_id: prompt_file`, `system_prompt_file: prompt.md`) and reads it
//!    through the bridge, as itself;
//! c) an EDIT of the file is the block after a RESTART (#868: the system block is fixed
//!    for a run, like a record edit); the placeholders are still filled (its own id), the
//!    replaced default is gone.
//!
//! Why whole product: the built host seeds `prompt.md` in a fresh project, the canvas AI reads it through its bridge, and an edit takes effect only after a real host restart; what the mock receives on the wire is checked.
//!
//! The model is the shared vLLM mock (`mocks::Mock`): it records each request and answers
//! "ok" to everything in plain text (a pass ends).

use fantastic_e2e::browser::canvas::yaml_or_empty;
use fantastic_e2e::browser::rig::{chat_cells, show_chat, Rig};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::mocks::{Mock, Request};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "prompt_file", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MARK: &str = "CUSTOM-SYS-63";

fn as_text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

/// What the mock saw, per pass: the request's system block and its newest message beside it
/// (a plain answer starts the runtime's no-call reminders, passes of their own, so "the
/// next request" may be one of those — a pass is found by what it answers).
fn seen(mock: &Mock) -> Vec<(String, String)> {
    pairs(&mock.passes())
}

fn pairs(passes: &[Request]) -> Vec<(String, String)> {
    passes
        .iter()
        .filter_map(|p| {
            let msgs = p.body_or_empty()["messages"].as_array().cloned().unwrap_or_default();
            let (first, last) = (msgs.first()?, msgs.last()?);
            (first["role"] == "system").then(|| (as_text(&first["content"]), as_text(&last["content"])))
        })
        .collect()
}

async fn passes(mock: &Mock, secs: f64, n: usize) -> bool {
    // the mock's own arrivals wake the read; `secs` is the guard
    mock.until(|m| seen(m).len() >= n, Duration::from_secs_f64(secs)).await
}

/// The index of the first request from `start` on answering `words`.
async fn pass_of(mock: &Mock, secs: f64, words: &str, start: usize) -> Option<usize> {
    let find = |m: &Mock| {
        let s = seen(m);
        (start..s.len()).find(|i| s[*i].1.contains(words))
    };
    mock.until(|m| find(m).is_some(), Duration::from_secs_f64(secs)).await;
    find(mock)
}

fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

async fn drive(rig: &mut Rig, mock: &Mock, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let prompt = rig.proj.join(".fantastic/prompt.md");
    let rp = rig.page(1600, 1000, &[]).await?;
    // a) seeded, the default layout
    let seeded = if prompt.exists() { std::fs::read_to_string(&prompt)? } else { String::new() };
    r.insert("seeded".into(), json!(seeded.starts_with("{self}\n\n{howto}\n\n## Building here\n") && seeded.contains("create_agent")));
    show_chat(&rp).await?;
    Ui::new(&rp).chat(0).say("hello").await?;
    r.insert("pass1".into(), json!(passes(mock, secs, 1).await));
    let s1 = seen(mock).first().map(|p| p.0.clone()).unwrap_or_default();
    info.insert("pass1".into(), json!(head(&s1, 300)));
    r.insert("pass1_default".into(), json!(s1.contains("You are `") && s1.contains("## Reaching other agents") && !s1.contains("{self}") && s1.contains("## Building here")));
    // b) the AI names the file
    let rec = fantastic_e2e::oslayer::walk(&rig.proj.join(".fantastic").join("agents"))
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n == "agent.yaml"))
        .map(|f| yaml_or_empty(&f))
        .find(|x| x["handler_module"] == "ai_chat.tools") // the chat names the file; its provider is another agent (#615)
        .unwrap_or_else(|| json!({}));
    info.insert("ai".into(), rec["id"].clone());
    r.insert("ai_names_file".into(), json!(rec["file_bridge_id"] == "prompt_file" && rec["system_prompt_file"] == "prompt.md"));
    let klog = std::fs::read(rig.proj.join(".fantastic").join("cli").join("kernel.log"))?;
    r.insert("records_persist".into(), json!(!String::from_utf8_lossy(&klog).contains("persist through 'prompt_file' failed")));
    // c) an edit is the block after a restart: the pass that answers the second message
    // the first pass's chain is over when the chat's header leaves its working phases
    let chat = Ui::new(&rp).chat(0);
    chat.wait_drawn(30.0).await?;
    Ui::new(&rp).until(30.0, || async { Ok(!["thinking", "streaming", "tool_calling"].contains(&chat.phase().await?.0.as_str())) }).await?;
    let before = seen(mock).len();
    rig.close_page(rp).await?;
    rig.stop().await;
    std::fs::write(&prompt, format!("{MARK} — you are on a test canvas.\n\n{{self}}\n"))?;
    rig.start().await?;
    let rp = rig.page(1600, 1000, &[]).await?;
    let chat = Ui::new(&rp).chat(0);
    let back = chat.wait_drawn(30.0).await?;
    r.insert("chat_back".into(), json!(back));
    chat.say("second-message").await?;
    let at = pass_of(mock, secs, "second-message", before).await;
    r.insert("pass2".into(), json!(at.is_some()));
    let s2 = at.map(|i| seen(mock)[i].0.clone()).unwrap_or_default();
    info.insert("pass2".into(), json!(head(&s2, 300)));
    let id = rec["id"].as_str().unwrap_or("?");
    r.insert("pass2_edited".into(), json!(s2.starts_with(MARK) && s2.contains(&format!("You are `{id}`")) && !s2.contains("## Reaching other agents")));
    rig.close_page(rp).await?;
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    // the model: the shared vLLM mock, answering "ok" to everything (a pass ends)
    let mock = Mock::vllm("stub").await?;
    mock.set_responder(|_| Some("ok".to_string()));
    // the AI's records: every count named, so nothing is read from the (stub) server
    let record = json!({"handler_module": "vllm_backend.tools", "endpoint": mock.url(), "model": "stub",
                        "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    rig.make_home()?;
    let (cells, agents) = chat_cells(&record, &[("chat_e63", [400, 300, 440, 520])]);
    rig.init(&cells, &agents, false).await?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let res = drive(&mut rig, &mock, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    let ok = r.values().all(truthy);
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info));
    let note = if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_e2e::mocks::Kind;

    fn pass(body: Value) -> Request {
        Request { method: "POST".into(), path: "/v1/chat/completions".into(), headers: Default::default(), body: Some(body), raw: Vec::new(), key: None, kind: Kind::Pass, answered: 200, reply: None, at: std::time::Instant::now() }
    }

    #[test]
    fn a_pass_is_kept_by_its_system_block_and_newest_message() {
        let got = pairs(&[
            pass(json!({"messages": [{"role": "system", "content": "SYS"}, {"role": "user", "content": "hi"}, {"role": "user", "content": [{"type": "text", "text": "x"}]}]})),
            pass(json!({"messages": [{"role": "user", "content": "no system"}]})),
            pass(json!("not a map")),
        ]);
        assert_eq!(got, vec![("SYS".to_string(), json!([{"type": "text", "text": "x"}]).to_string())]);
    }
}
