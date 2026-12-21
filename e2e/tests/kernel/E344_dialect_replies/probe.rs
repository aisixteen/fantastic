//! kernel/dialect_replies — every kind of reply in the chat's own call form (#1313). NO MODEL.
//!
//! Why whole product: a reply passes the bus, the store and the assembly of a request before a model server reads it; only that request shows the form a model really gets.
//!
//! One chat per form reads a code file and a `.json` file, lists of files, a program's answer
//! with null, an empty list and an empty object, an error, a body too large to inline, a
//! job's end, and a reply another chat, of another form, passed on to it.

use fantastic_e2e::ai::forms::{Form, FORMS};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{
    dialects::{program, Chat},
    idle,
};
use fantastic_e2e::lines::all;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use futures_util::future::join_all;
use serde_json::{json, Value};
use std::path::Path;

use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "dialect_replies",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CODE: [&str; 4] = [
    "if a < b && c > d {",
    "\ts = \"q\\\"\";",
    "</parameter> &lt; `tick",
    "}",
];
const DATA: &str = "{\"name\": \"x\", \"list\": [1, 2]}";
/// The program: one answer with every kind of value.
const ANSWER: &str =
    "{'text': 'a < b', 'none': None, 'empty': [], 'nothing': '', 'some': ['x', 2, True]}";

/// What one form's chat proved: each check with its words.
type Proved = Vec<(bool, String)>;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let work = oslayer::mkdtemp("e2e-dialect-replies-")?;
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
    let d = work.join("files");
    std::fs::create_dir_all(d.join("hollow"))?;
    std::fs::write(d.join("code.rs"), format!("{}\n", CODE.join("\n")))?;
    std::fs::write(d.join("data.json"), format!("{DATA}\n"))?;
    let big: String = (0..12_000)
        .map(|i| format!("row {i} of a long file\n"))
        .collect();
    std::fs::write(d.join("big.txt"), big)?;
    let mut prog = program(
        work,
        "prog",
        &format!("import fantastic_agent as fa\n\nfa.serve({{'answer': lambda p: {ANSWER}}})\n"),
        &json!({"answer": {"doc": "One answer.", "schema": {"type": "object", "properties": {}}}}),
    )?;
    prog["id"] = json!("prog");
    for rec in [
        json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "files", "root": "files", "allow": ["."]}),
        json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": "ex", "cwd": d.to_string_lossy(), "allowed": ["(?s).*"]}),
        prog,
    ] {
        let made = hk.create(rec.clone()).await?;
        c.need(
            made["id"] == rec["id"],
            format!("create {}: {}", rec["id"], short(&made, 300)),
        );
    }
    every_form(hk, work, c).await;
    Ok(())
}

async fn one(hk: &HostKernel, _work: &Path, f: Form) -> Result<Proved> {
    let mut out = Proved::new();
    let id = format!("chat_{}", f.id);
    let lines = json!({"files": all(), "ex": all(), "prog": all()});
    let chat = Chat::open(hk, f, &id, lines.clone(), json!({})).await?;
    let ask = |target: &str, p: Value| f.send(target, &p);

    // one answer per file read: two reads of one verb have one header each, the newest is looked at
    chat.step(
        hk,
        ask("files", json!({"type": "read", "path": "code.rs"})),
        1,
    )
    .await?;
    let code = chat.reply("files", "read");
    out.push((
        code.starts_with(f.reply_opener()),
        format!("a read opens in its form: {}", cut(&code, 200)),
    ));
    for l in CODE {
        out.push((
            code.contains(&f.field("text", &json!(l))),
            format!("the line {l:?} as it is: {}", cut(&code, 900)),
        ));
    }
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let calls = [
        ask("files", json!({"type": "read", "path": "data.json"})),
        ask("files", json!({"type": "list", "path": "hollow"})),
        ask("prog", json!({"type": "answer"})),
        ask("files", json!({"type": "delete", "path": "not/there.txt"})),
        ask(
            "ex",
            json!({"type": "start", "command": py, "args": ["-c", "print('<end>')"]}),
        ),
    ];
    chat.step(hk, calls.join("\n"), calls.len()).await?;
    let data = chat.reply("files", "read");
    out.push((
        data.contains(&f.field("text", &json!(DATA))),
        format!("a .json file's line as it is: {}", cut(&data, 400)),
    ));
    let list = chat.reply("files", "list");
    out.push((
        list.contains(&f.field("files", &json!([]))),
        format!("an empty list: {}", cut(&list, 300)),
    ));
    let said = chat.reply("prog", "answer");
    for (k, v) in [
        ("text", json!("a < b")),
        ("none", Value::Null),
        ("empty", json!([])),
        ("nothing", json!("")),
        ("some", json!(["x", 2, true])),
    ] {
        out.push((
            said.contains(&f.field(k, &v)),
            format!("{k} = {v}: {}", cut(&said, 500)),
        ));
    }
    let err = chat.reply("files", "delete");
    out.push((
        err.contains(f.reply_opener()) && err.contains("error"),
        format!("an error: {}", cut(&err, 500)),
    ));

    // the job's end is a message of its own: the request after it holds it
    let ended = || {
        let t = chat.read();
        let at = t.find("<end>");
        at.is_some() && t.contains(&f.field("exit_code", &json!(0)))
    };
    chat.model.until(|_| ended(), Duration::from_secs(30)).await;
    out.push((
        ended(),
        format!("a job's end: {}", cut(&tail(&chat.read(), 900), 900)),
    ));
    idle(hk, &[id.as_str()], Duration::from_secs(30)).await?;

    chat.step(
        hk,
        ask(
            "files",
            json!({"type": "read", "path": "big.txt", "limit": 12000}),
        ),
        1,
    )
    .await?;
    let held = chat.reply("files", "read");
    out.push((
        held.contains("NOT inlined") && held.len() < 20_000,
        format!("a held body ({} bytes): {}", held.len(), cut(&held, 500)),
    ));

    // a chat of another form asks, and names this one as who gets the reply
    let other = if f.id == "json" {
        Form::of("xml")
    } else {
        Form::of("json")
    };
    let from = format!("from_{}", f.id);
    let mut more = lines;
    more[&id] = all();
    let asker = Chat::open(hk, other, &from, more, json!({})).await?;
    let before = chat.model.pass_count();
    asker
        .step(
            hk,
            other.send_routed(
                &json!({"target_id": "files", "reply_to": id}),
                &json!({"type": "read", "path": "code.rs"}),
            ),
            0,
        )
        .await?;
    chat.model
        .until(|m| m.pass_count() > before, Duration::from_secs(30))
        .await;
    idle(hk, &[id.as_str()], Duration::from_secs(30)).await?;
    let text = chat.read();
    let n = text.matches(&f.field("text", &json!(CODE[0]))).count();
    out.push((
        n == 2,
        format!(
            "the reply passed on is in its form too ({n} of 2): {}",
            cut(&tail(&text, 1200), 1200)
        ),
    ));
    let slips = chat.slips();
    out.push((
        slips.is_empty(),
        format!("no other form in what it reads: {slips:?}"),
    ));
    asker.model.stop();
    Ok(out)
}

/// The last `n` chars of `t`.
fn tail(t: &str, n: usize) -> String {
    let c: Vec<char> = t.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}
