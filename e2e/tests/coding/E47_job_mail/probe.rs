//! coding/job_mail — the model STEERS a running job by mail mid-run. LLM-driven.
//!
//! Why whole product: a real running program declares `steer` over its control fd and a real model mails it; the job's inbox receives it.
//!
//! Codex `unified_exec_stdin_*.rs`: interact with a live process. Our native path:
//! a running program declares verbs of its own (`declare_verbs`, over its control fd,
//! to its own agent); a call of one of them is MAIL delivered to the job's inbox. The
//! probe plants a worker that declares `steer` and blocks listening for one inbox
//! message; the MODEL starts it and then sends the runner `steer` — which lands as
//! mail — and the worker writes the mailed token and exits. The steer file is the oracle: prose about mailing cannot forge
//! it.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::browser::dev_surface::re_escape;
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::pyexec::python;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "job_mail", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const RUNNER: &str = "job_runner";
const FB: &str = "mail_fb";

// A minimal fantastic-aware worker on the raw control fd ([4-byte BE len | kind 'T' |
// json]). Mail is only a verb the program declared (#651): it first declares `steer`
// (token: string) to its own agent (`send` declare_verbs to FANTASTIC_SELF_ID, after
// subscribing with `onmessage`), checks the reply, blocks for ONE `inbox` frame —
// `{op: inbox, payload: {type: steer, token}}` — writes its `token`, and exits.
const WORKER: &str = r#"
import os, json, struct, socket
_s = socket.socket(fileno=int(os.environ["FANTASTIC_CTRL_FD"]))
def _rn(n):
    b = b""
    while len(b) < n:
        c = _s.recv(n - len(b))
        if not c:
            return None
        b += c
    return b
def _put(m):
    body = b"T" + json.dumps(m).encode("utf-8")
    _s.sendall(struct.pack(">I", len(body)) + body)
def _get():
    while True:
        h = _rn(4)
        if h is None:
            return None
        (n,) = struct.unpack(">I", h)
        body = _rn(n)
        if body is None:
            return None
        if body[:1] == b"T":
            return json.loads(body[1:].decode("utf-8"))
_put({"op": "onmessage"})
_put({"op": "send", "rid": "1", "target": os.environ["FANTASTIC_SELF_ID"], "payload": {
    "type": "declare_verbs", "verbs": [{
        "name": "steer", "description": "steer the worker: it writes the token and exits",
        "inputSchema": {"type": "object", "properties": {"token": {"type": "string"}}, "required": ["token"]}}]}})
while True:
    m = _get()
    if m is None:
        break
    if m.get("op") == "reply" and m.get("rid") == "1":
        if not (m.get("data") or {}).get("declared"):
            raise SystemExit("declare_verbs refused: " + json.dumps(m.get("data")))
    elif m.get("op") == "inbox":
        tok = (m.get("payload") or {}).get("token")
        if tok:
            open("steered.txt", "w").write(str(tok))
            break
"#;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_mail_", &[RUNNER, FB, "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let interp = python()?.display().to_string();
    rig.write("worker.py", WORKER)?;
    // the ai's chat leg — without one, history is RAM-empty and each pass is amnesiac.
    rig.file_agent(FB, ".", None).await?;
    let allowed = format!("{} worker\\.py", re_escape(&interp));
    rig.exec_agent(RUNNER, &rig.cwd(), std::slice::from_ref(&allowed), &lines::runs(&[&allowed], ""), None).await?;

    let token = format!("steer-{}", token_hex(3));
    let task = format!(
        "The runner `{RUNNER}` runs a worker that, once started, BLOCKS \
waiting for one piece of mail, then acts on it. Do two things: \
(1) start the worker — reflect `{RUNNER}`: its description names the \
exact allowed command, then {{type:'start', command, args}}. (2) Steer it: send \
`{RUNNER}` the message {{\"type\":\"steer\",\"token\":\"{token}\"}} \
— the running worker declares the verb `steer` itself, so the call is \
delivered to it as MAIL. The worker writes the token and exits. \
When you have sent the steer, {DONE}."
    );
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(RUNNER, lines::all()), ("user", lines::all())]);
    let (_, transcript) = rig.solo(bk, Solo { can, record: map(&[]), task: &task, client: "mail" }).await?;
    // NO EVENT: the mailed worker writes its file after `solo` returns; the disk tells the run nothing
    tokio::time::sleep(Duration::from_millis(1500)).await; // let the mailed worker write + exit
    let steered = rig.read("steered.txt").map(|t| t.trim().to_string()).unwrap_or_default();
    let checks = vec![
        check("the worker received the mailed token", steered == token),
        check("the model started the job", transcript.contains(r#""type":"start""#)),
        check("the model sent the steer mail", transcript.contains(r#""type":"steer""#)),
    ];
    let fail = format!("a job_mail check failed (steered={})", fantastic_e2e::ai::proxy::quote_str(&serde_json::json!(steered)));
    Ok(verdict_of(&checks, "started a job and steered it live by mail", &fail))
}
