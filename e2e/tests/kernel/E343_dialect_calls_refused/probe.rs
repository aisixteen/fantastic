//! kernel/dialect_calls_refused — good and bad calls in one answer, in six call forms (#1313). NO MODEL.
//!
//! Why whole product: the called agent's entry refuses, and the words must come back to the live model server in the chat's own form, precise enough to correct the call.
//!
//! One chat per form: a read, and an edit with a wrong number in a list member, a rename with
//! an unknown and a missing argument, an `open_view` with a wrong word. Then the same three
//! written right.

use fantastic_e2e::ai::forms::{Form, FORMS};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::dialects::Chat;
use fantastic_e2e::lines::all;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use futures_util::future::join_all;
use serde_json::{json, Value};
use std::path::Path;

pub const PROBE: Probe = Probe {
    id: "dialect_calls_refused",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// What one form's chat proved: each check with its words.
type Proved = Vec<(bool, String)>;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let work = oslayer::mkdtemp("e2e-dialect-refused-")?;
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
        std::fs::write(d.join("a.txt"), "one\n")?;
        std::fs::write(d.join("b.txt"), "two\n")?;
    }
    let made = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "files", "root": "files", "allow": ["."]})).await?;
    c.need(
        made["id"] == "files",
        format!("create files: {}", short(&made, 200)),
    );
    every_form(hk, work, c).await;
    Ok(())
}

async fn one(hk: &HostKernel, work: &Path, f: Form) -> Result<Proved> {
    let mut out = Proved::new();
    let dir = work.join("files").join(f.id);
    let at = |n: &str| format!("{}/{n}", f.id);
    let id = format!("chat_{}", f.id);
    let chat = Chat::open(
        hk,
        f,
        &id,
        json!({"files": {"call": ["*"], "create": {"who": ["*"], "what": "*"}}}),
        json!({}),
    )
    .await?;
    let hunk = "<<<<<<< SEARCH\none\n=======\nONE\n>>>>>>> REPLACE\n";
    let view = format!("view_{}", f.id);
    let calls = |right: bool| -> Vec<Value> {
        let hunks = if right { json!(1) } else { json!("two") };
        let to = if right { "new_path" } else { "nwe_path" };
        let mut rename = json!({"type": "rename", "old_path": at("b.txt")});
        rename[to] = json!(at("c.txt"));
        vec![
            json!({"type": "edit", "edits": [{"path": at("a.txt"), "hunks": hunks}], "bytes": hunk}),
            rename,
            json!({"type": "open_view", "path": at("a.txt"), "kind": if right { "file" } else { "flie" }, "id": view}),
        ]
    };
    let written = |p: Vec<Value>| {
        p.iter()
            .map(|p| f.send("files", p))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let read = f.send("files", &json!({"type": "read", "path": at("a.txt")}));
    chat.step(hk, format!("Trying.\n{read}\n{}", written(calls(false))), 4)
        .await?;
    let good = chat.reply("files", "read");
    out.push((
        good.contains(&f.field("text", &Value::from("one"))),
        format!("the good call runs: {}", cut(&good, 300)),
    ));
    for (verb, names) in [
        ("edit", vec!["edits[0].hunks", "two", "int"]),
        ("rename", vec!["nwe_path", "new_path"]),
        ("open_view", vec!["kind", "flie", "file", "folder"]),
    ] {
        let told = chat.reply("files", verb);
        // the header may be followed by a line that says whose fault it is
        let own = told.contains(f.reply_opener()) && told.contains("bad_arg");
        out.push((
            own,
            format!(
                "{verb}: the refusal is in the chat's form: {}",
                cut(&told, 700)
            ),
        ));
        let missing: Vec<&&str> = names.iter().filter(|n| !told.contains(**n)).collect();
        out.push((
            missing.is_empty(),
            format!("{verb}: the refusal lacks {missing:?}: {}", cut(&told, 700)),
        ));
    }
    let a = std::fs::read_to_string(dir.join("a.txt"))?;
    out.push((
        a == "one\n" && dir.join("b.txt").exists(),
        "no refused call did anything".into(),
    ));
    let slips = chat.slips();
    out.push((
        slips.is_empty(),
        format!("no other form in what it reads: {slips:?}"),
    ));

    chat.step(hk, format!("Again.\n{}", written(calls(true))), 3)
        .await?;
    let a = std::fs::read_to_string(dir.join("a.txt"))?;
    out.push((
        a == "ONE\n" && dir.join("c.txt").exists() && !dir.join("b.txt").exists(),
        format!("the corrected edit and rename pass: {a:?}"),
    ));
    let v = hk.send(&view, json!({"type": "reflect"})).await?;
    out.push((
        v["view"] == "file",
        format!(
            "the corrected open_view passes: {}, {}",
            short(&v, 300),
            cut(&chat.reply("files", "open_view"), 500)
        ),
    ));
    Ok(out)
}
