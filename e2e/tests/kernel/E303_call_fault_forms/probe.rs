//! kernel/call_fault_forms — call faults, told in each call form (#1159, #1313), against
//! SCRIPTED models. NO MODEL.
//!
//! Why whole product: the hint is read in the request a live model server receives after a refused call, on the packaged host, for a chat of each call form.
//!
//! A local OpenAI-compatible server plays the model; the kernel's own `ai_chat.tools` chat
//! (`json`, `xml` and a model family's own form, one chat each, at once) completes through a
//! `vllm_backend` provider on the PACKAGED Rust host, every call from the test through `web_rest`.
//!
//! SCRIPT, per form: a call naming no tool, written in the chat's form; then a plain answer
//! and `done`. The request after the first answer holds the report: the malformed-call
//! head, a `send` shown in the chat's own form, and no call of another form. The `xml` chat
//! then writes a call for every way its elements can be written wrong; each is told.

use fantastic_e2e::ai::forms::Form;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{dialects::Chat, last_user};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::cut;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use futures_util::future::join_all;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "call_fault_forms", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const HEAD: &str = "[malformed call — nothing ran]";
/// What the arguments of a `send` can be written as wrongly in the `xml` form, and the words
/// that tell it.
const WRONG: [(&str, &str); 7] = [
    ("<parameter name=\"payload\">\n<parameter name=\"type\">read\n</parameter>", "never closes"),
    ("<parameter name=\"payload\"><parameter name=\"type\">read</parameter>words between<parameter name=\"path\">a</parameter></parameter>", "stands between the values"),
    ("<parameter name=\"payload\"><parameter name=\"type\">read</parameter><parameter name=\"type\">list</parameter></parameter>", "written twice"),
    ("<parameter name=\"payload\"><parameter name=\"type\">read</parameter><item>a</item></parameter>", "both named values and items"),
    ("<parameter name='payload'>x</parameter>", "cannot be read"),
    ("<parameter name=\"payload\"><parameter name=\"type\">read</parameter></parameter></item>", "closes nothing"),
    ("<parameter name=\"payload\">{\"type\":\"read\"}</parameter>", "holds JSON"),
];

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let work = oslayer::mkdtemp("e2e-call-fault-forms-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let runs = join_all(["json", "xml", "qwen35"].map(|id| {
        let hk = &hk;
        async move { (id, steps(hk, Form::of(id)).await) }
    }))
    .await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    for (id, run) in runs {
        for (ok, what) in run? {
            c.need(ok, format!("{id}: {what}"));
        }
    }
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, f: Form) -> Result<Vec<(bool, String)>> {
    let mut out = Vec::new();
    let chat = Chat::open(hk, f, &format!("ai_{}", f.id), json!({}), json!({})).await?;
    chat.step(hk, format!("Trying.\n{}", f.write("no_such_tool", &json!({}))), 0).await?;
    let passes = chat.model.passes();
    out.push((passes.len() == 2, format!("the fault is asked again once, then the chat settles: {}", passes.len())));
    let report = passes.get(1).map(last_user).unwrap_or_default();
    out.push((report.starts_with(HEAD), format!("the report opens with the head: {:?}", cut(&report, 300))));
    out.push((report.contains(f.opener()), format!("the hint writes a call in the chat's form: {:?}", cut(&report, 400))));
    let slips = chat.slips();
    out.push((slips.is_empty(), format!("no call of another form in what it reads: {slips:?}")));
    if f.id != "xml" {
        return Ok(out);
    }
    let target = "<parameter name=\"routing\"><parameter name=\"target_id\">files</parameter></parameter>";
    let calls = WRONG.map(|(payload, _)| format!("<invoke name=\"send\">\n{target}\n{payload}\n</invoke>"));
    for (call, (_, words)) in calls.iter().zip(WRONG) {
        let had = chat.model.pass_count();
        chat.step(hk, format!("Trying.\n{call}"), 0).await?;
        let passes = chat.model.passes();
        let report = passes.get(had + 1).map(last_user).unwrap_or_default();
        out.push((passes.len() == had + 2 && report.contains(words), format!("{words:?} is told of {call:?} in {} requests: {:?}", passes.len() - had, cut(&report, 700))));
    }
    Ok(out)
}
