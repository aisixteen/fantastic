//! kernel/dialect_calls_carried — arguments a call only carries, in six call forms (#1313). NO MODEL.
//!
//! Why whole product: the types come from the called agent's own words (a scheduled call's target, a program's schema, a remote server's list), known only to the running host.
//!
//! One chat per form schedules a job whose call holds a list and a terminal size and fires it,
//! calls a program agent's verb and a mock MCP tool; both take an integer, a yes/no, a list
//! and a type named by `$ref`.

use fantastic_e2e::ai::forms::{Form, FORMS};
use fantastic_e2e::fixtures::{get, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{
    dialects::{program, Chat},
    until,
};
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::mcp::Fake;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use futures_util::future::join_all;
use serde_json::{json, Value};
use std::path::Path;

use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "dialect_calls_carried",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const KEY_VAR: &str = "E2E_DIALECT_MCP_KEY";
const JOB: &str = "import os,sys; s=os.get_terminal_size(); open(sys.argv[1],'w').write('%d x %d %s' % (s.columns, s.lines, sys.argv[2:]))";

/// What one form's chat proved: each check with its words.
type Proved = Vec<(bool, String)>;

/// A schema with an integer, a yes/no, a list and a referenced type.
fn schema() -> Value {
    json!({"type": "object", "$defs": {"spot": {"type": "object", "properties": {"line": {"type": "integer"}, "tag": {"type": "string"}}}},
           "properties": {"form": {"type": "string"}, "n": {"type": "integer"}, "ok": {"type": "boolean"},
                          "ids": {"type": "array", "items": {"type": "integer"}}, "spot": {"$ref": "#/$defs/spot"}, "text": {"type": "string"}},
           "required": ["n"]})
}

/// The arguments of both, `text` a text that looks like a number.
fn arguments(f: Form) -> Value {
    json!({"form": f.id, "n": 7, "ok": true, "ids": [3, 5], "spot": {"line": 12, "tag": "1.50"}, "text": "007"})
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let key = format!("mcp-e2e-{}", token_hex(12));
    // the kernel's store reads it, never a record
    spec.env.push((KEY_VAR.to_string(), key.clone()));
    let fake = Fake::serving(
        &key,
        vec![
            json!({"name": "typed", "description": "Takes typed values.", "inputSchema": schema()}),
        ],
    )
    .await?;
    let work = oslayer::mkdtemp("e2e-dialect-carried-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &work, &fake, &mut c).await;
    hk.close().await;
    fake.server.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, work: &Path, fake: &Fake, c: &mut Checks) -> Result<()> {
    std::fs::create_dir_all(work.join("files"))?;
    let r = hk
        .send(&hk.root_id, json!({"type": "update_agent", "id": "creds",
                                  "refs": {"mcp": {"host": format!("127.0.0.1:{}", fake.server.port), "env": {"api_key": KEY_VAR}}}}))
        .await?;
    c.need(
        r["updated"] == true,
        format!("the key's ref: {}", short(&r, 200)),
    );
    let mut prog = program(work, "prog", "import json\nimport fantastic_agent as fa\n\nfa.serve({'typed': lambda p: {'got': json.dumps({k: p[k] for k in ('n', 'ok', 'ids', 'spot', 'text')}, sort_keys=True)}})\n",
                           &json!({"typed": {"doc": "Says what it got.", "schema": schema()}}))?;
    prog["id"] = json!("prog");
    for rec in [
        json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": "ex", "cwd": work.join("files").to_string_lossy(), "allowed": ["(?s).*"]}),
        json!({"parent_id": "rest", "handler_module": "mcp_client.tools", "id": "mcp", "url": fake.url(), "credentials": {"store": "creds", "ref": "mcp"},
               "can": {"creds": get()}}),
        prog,
    ] {
        let made = hk.create(rec.clone()).await?;
        c.need(
            made["id"] == rec["id"],
            format!("create {}: {}", rec["id"], short(&made, 300)),
        );
    }
    c.need(
        fake.calls_beyond("tools/list", 0, 30.0).await,
        "the remote tools are listed",
    );
    let runs = join_all(
        FORMS
            .iter()
            .map(|f| async move { (f.id, one(hk, work, fake, *f).await) }),
    )
    .await;
    for (id, run) in runs {
        match run {
            Ok(checks) => checks.into_iter().for_each(|(ok, what)| {
                c.need(ok, format!("{id}: {what}"));
            }),
            Err(e) => c.fail(format!("{id}: {e}")),
        }
    }
    Ok(())
}

async fn one(hk: &HostKernel, work: &Path, fake: &Fake, f: Form) -> Result<Proved> {
    let mut out = Proved::new();
    let sch = format!("sch_{}", f.id);
    let made = hk.create(json!({"parent_id": "rest", "handler_module": "scheduler.tools", "id": sch, "can": {"ex": all()}})).await?;
    out.push((
        made["id"] == sch.as_str(),
        format!("create {sch}: {}", short(&made, 300)),
    ));
    let chat = Chat::open(
        hk,
        f,
        &format!("chat_{}", f.id),
        json!({sch.as_str(): all(), "prog": all(), "mcp": all()}),
        json!({}),
    )
    .await?;
    let with_type = |mut v: Value| {
        v["type"] = json!("typed");
        v
    };
    let file = format!("{}.txt", f.id);
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let calls = [
        f.send(&sch, &json!({"type": "schedule", "target": "ex", "interval_seconds": 86_400,
                              "payload": {"type": "start", "command": py, "args": ["-c", JOB, file, "7"], "pty": {"cols": 91, "rows": 17}}})),
        f.send("prog", &with_type(arguments(f))),
        f.send("mcp", &with_type(arguments(f))),
    ];
    chat.step(hk, calls.join("\n"), calls.len()).await?;

    let mut want = arguments(f);
    want.as_object_mut().expect("a map").shift_remove("form");
    let said = chat.reply("prog", "typed");
    let py_json = "{\"ids\": [3, 5], \"n\": 7, \"ok\": true, \"spot\": {\"line\": 12, \"tag\": \"1.50\"}, \"text\": \"007\"}";
    out.push((
        said.contains(&f.field("got", &json!(py_json))),
        format!("the program gets typed values: {}", cut(&said, 600)),
    ));
    let sent = fake
        .calls("tools/call")
        .into_iter()
        .map(|(_, b)| b["params"]["arguments"].clone())
        .find(|a| a["form"] == f.id)
        .unwrap_or(Value::Null);
    let same = want
        .as_object()
        .into_iter()
        .flatten()
        .all(|(k, v)| sent[k] == *v);
    out.push((
        same,
        format!(
            "the remote tool gets typed values: {sent}, {}",
            cut(&chat.reply("mcp", "typed"), 400)
        ),
    ));

    let all = hk.send(&sch, json!({"type": "list"})).await?;
    let mine = all["schedules"]
        .as_array()
        .and_then(|a| a.iter().find(|s| s.to_string().contains(&file)))
        .cloned()
        .unwrap_or(Value::Null);
    out.push((
        mine["interval_seconds"] == json!(86_400),
        format!(
            "the schedule: {}, {}",
            short(&mine, 500),
            cut(&chat.reply(&sch, "schedule"), 400)
        ),
    ));
    let sid = ["id", "schedule_id"]
        .iter()
        .map(|k| &mine[*k])
        .find(|v| v.is_string())
        .cloned()
        .unwrap_or(Value::Null);
    chat.step(
        hk,
        f.send(&sch, &json!({"type": "tick_now", "schedule_id": sid})),
        1,
    )
    .await?;
    let read = || std::fs::read_to_string(work.join("files").join(&file)).unwrap_or_default();
    let want = "91 x 17 ['7']";
    until(Duration::from_secs(20), || async { Ok(read() == want) }).await?;
    out.push((
        read() == want,
        format!(
            "the fired call runs typed: {:?}, {}",
            read(),
            cut(&chat.reply(&sch, "tick_now"), 400)
        ),
    ));
    let slips = chat.slips();
    out.push((
        slips.is_empty(),
        format!("no other form in what it reads: {slips:?}"),
    ));
    Ok(out)
}
