//! kernel/dialect_calls_typed — the same real calls in six call forms (#1313). NO MODEL.
//!
//! Why whole product: what a model writes as text must reach a file, a process and a record with its type, through the packaged host; the results are read outside the chat.
//!
//! One chat per form, all at once: a write whose body holds the form's own call, an edit of
//! two files, a job with a terminal size, a search by row id, an agent made with grants,
//! prices and a child, a field removed with null.

use fantastic_e2e::ai::forms::{Form, FORMS};
use fantastic_e2e::fixtures::provider;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{
    dialects::{provider_of, Chat},
    until,
};
use fantastic_e2e::lines::{all, ROOT};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use futures_util::future::join_all;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "dialect_calls_typed",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The job: the size of its terminal and its arguments, into a file.
const JOB: &str = "import os,sys; s=os.get_terminal_size(); open(sys.argv[1],'w').write('%d x %d %s' % (s.columns, s.lines, sys.argv[2:]))";

/// What one form's chat proved: each check with its words.
type Proved = Vec<(bool, String)>;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let work = oslayer::mkdtemp("e2e-dialect-typed-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &work, &mut c).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// Every form's chat at once; a chat that stops is a failed check of its own.
async fn every_form(hk: &HostKernel, work: &Path, c: &mut Checks) {
    let runs = join_all(
        FORMS
            .iter()
            .map(|f| async move { (f.id, one(hk, work, *f).await) }),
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
}

async fn steps(hk: &HostKernel, work: &Path, c: &mut Checks) -> Result<()> {
    for f in FORMS {
        let d = work.join("files").join(f.id);
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("a.txt"), "one\ntwo\n")?;
        std::fs::write(d.join("b.txt"), "three\nfour\n")?;
    }
    let made = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "files", "root": "files", "allow": ["."]})).await?;
    c.need(
        made["id"] == "files",
        format!("create files: {}", short(&made, 200)),
    );
    let made = hk
        .create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": "ex", "cwd": work.join("files").to_string_lossy(),
                       "allowed": ["(?s).*"]}))
        .await?;
    c.need(
        made["id"] == "ex",
        format!("create ex: {}", short(&made, 200)),
    );
    every_form(hk, work, c).await;
    Ok(())
}

async fn one(hk: &HostKernel, work: &Path, f: Form) -> Result<Proved> {
    let mut out = Proved::new();
    let id = format!("chat_{}", f.id);
    let dir = work.join("files").join(f.id);
    let lines = json!({"files": all(), "ex": all()});
    let chat = Chat::open(hk, f, &id, lines, json!({})).await?;
    // its line on itself names an id that exists only now
    let prov = provider_of(&id);
    let own = json!({"files": all(), "ex": all(), "memory": all(), prov: provider(), id.as_str(): {"create": {"who": ["*"], "what": "*"}, "call": ["*"]}});
    let r = hk
        .send(
            &hk.root_id,
            json!({"type": "update_agent", "id": id, "can": own}),
        )
        .await?;
    out.push((
        r["updated"] == true,
        format!("its own line: {}", short(&r, 300)),
    ));
    // 1 · bodies, counts, lists, objects
    let body = format!(
        "if a < b && c > d {{\n\ts = \"q\\\"\";\n}}\n```\nodd ` tick <think>\n</parameter>\n<item>x</item>\n&lt;/parameter> &amp; &\n{}\n",
        f.stop("a call inside a file's text")
    );
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let hunk = |a: &str, b: &str| format!("<<<<<<< SEARCH\n{a}\n=======\n{b}\n>>>>>>> REPLACE\n");
    let at = |n: &str| format!("{}/{n}", f.id);
    let calls = [
        f.send("files", &json!({"type": "write", "path": at("code.rs"), "bytes": body})),
        f.send("files", &json!({"type": "edit", "edits": [{"path": at("a.txt"), "hunks": 2}, {"path": at("b.txt"), "hunks": 1}], "dry_run": false,
                                "bytes": format!("{}{}{}", hunk("one", "ONE"), hunk("two", "TWO"), hunk("four", "4 < 5"))})),
        f.send("ex", &json!({"type": "start", "command": py, "args": ["-c", JOB, at("job.txt"), "7", "a <b> & c"], "pty": {"cols": 91, "rows": 17}})),
    ];
    chat.step(hk, format!("Working.\n{}", calls.join("\n")), calls.len())
        .await?;
    let got = std::fs::read_to_string(dir.join("code.rs")).unwrap_or_default();
    out.push((
        got == body,
        format!("the body lands byte for byte: {got:?} for {body:?}"),
    ));
    let two: Vec<String> = ["a.txt", "b.txt"]
        .iter()
        .map(|n| std::fs::read_to_string(dir.join(n)).unwrap_or_default())
        .collect();
    out.push((
        two == ["ONE\nTWO\n", "three\n4 < 5\n"],
        format!(
            "the edit of two files: {two:?}, {}",
            cut(&chat.reply("files", "edit"), 300)
        ),
    ));
    let job = dir.join("job.txt");
    let want = "91 x 17 ['7', 'a <b> & c']";
    let read = || std::fs::read_to_string(&job).unwrap_or_default();
    until(Duration::from_secs(20), || async { Ok(read() == want) }).await?;
    out.push((
        read() == want,
        format!(
            "the job's list and terminal size: {:?}, {}",
            read(),
            cut(&chat.reply("ex", "start"), 300)
        ),
    ));

    // 2 · a search in one row, an agent with maps, numbers and a child
    let rows = hk.send(&id, json!({"type": "rows", "limit": 50})).await?;
    let first = rows["rows"]
        .as_array()
        .and_then(|r| r.iter().find(|r| r.to_string().contains("Go on.")))
        .map(|r| r["id"].clone())
        .unwrap_or(Value::Null);
    out.push((
        first.is_i64(),
        format!("the row of the first message: {}", short(&rows, 300)),
    ));
    let (made_id, child) = (format!("p_{}", f.id), format!("k_{}", f.id));
    let can = json!({"memory": {"call": ["get", "put"]}, "$parent": {"call": ["send"]}});
    let prices = json!({"m-1.5": {"input": 1.5, "output": 3}});
    let calls = [
        f.send(&id, &json!({"type": "grep", "query": "go on", "ids": [first]})),
        f.send(ROOT, &json!({"type": "create_agent", "handler_module": "vllm_backend.tools", "parent_id": id, "id": made_id, "endpoint": "http://127.0.0.1:9/v1",
                             "model": "m-1.5", "context_window": 4096, "temperature": 0.5, "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory",
                             "prices": prices, "can": can,
                             "agents": [{"handler_module": "file_bridge.tools", "id": child, "allow": ["x"], "readonly": true}]})),
    ];
    chat.step(hk, format!("Making.\n{}", calls.join("\n")), calls.len())
        .await?;
    let found = chat.reply(&id, "grep");
    out.push((
        found.contains(&f.field("total", &json!(1))),
        format!("a search in one row: {}", cut(&found, 400)),
    ));
    // a record reaches its file a moment after its reply
    until(Duration::from_secs(20), || async {
        Ok(hk.stored(&child)?["id"] == child.as_str())
    })
    .await?;
    let rec = hk.stored(&made_id)?;
    out.push((
        rec["prices"] == prices
            && rec["can"] == can
            && rec["temperature"] == json!(0.5)
            && rec["context_window"] == json!(4096),
        format!(
            "the made record holds typed values: {}, {}",
            short(&rec, 700),
            cut(&chat.reply(ROOT, "create_agent"), 500)
        ),
    ));
    let rec = hk.stored(&child)?;
    out.push((
        rec["allow"] == json!(["x"])
            && rec["readonly"] == json!(true)
            && rec["parent_id"] == made_id.as_str(),
        format!("and its child's: {}", short(&rec, 300)),
    ));

    // 3 · null removes a field
    let r = f.send(ROOT, &json!({"type": "update_agent", "id": made_id, "temperature": null, "context_window": 8192}));
    chat.step(hk, r, 1).await?;
    until(Duration::from_secs(20), || async {
        Ok(hk.stored(&made_id)?["context_window"] == json!(8192))
    })
    .await?;
    let rec = hk.stored(&made_id)?;
    out.push((
        rec["temperature"].is_null() && rec["context_window"] == json!(8192),
        format!(
            "null removes a field: {}, {}",
            short(&rec, 500),
            cut(&chat.reply(ROOT, "update_agent"), 400)
        ),
    ));
    let slips = chat.slips();
    // the file body it wrote is in its history: a call of its own form, none of another
    out.push((
        slips.is_empty(),
        format!("no other form in what it reads: {slips:?}"),
    ));
    Ok(out)
}
