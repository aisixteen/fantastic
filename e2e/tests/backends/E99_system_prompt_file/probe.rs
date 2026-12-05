//! backends/system_prompt_file — an AI agent's system block from a FILE. NO MODEL.
//!
//! A scripted Responses endpoint (the shared Responses mock, `mocks`: every pass answers `done`,
//! every request body recorded — the system block is its `instructions`) and, on the
//! PACKAGED host of `RUNTIME` (rust), every call through `web_rest`: a `file_bridge`
//! exposing `prompt.md`, its file view `pf` of that path, and an AI agent whose record names
//! `file_bridge_id` (the view) + `system_prompt_file` (the view's path). The agent reads the
//! file THROUGH the view, as itself, with the view's own verbs only (its own `pf` line:
//! `read`, `watch`; nothing keeps a list of callers). Not set → nothing looked up, the
//! default block; set and unusable → the pass FAILS loud (its `failed` status names why),
//! the model is never called:
//!
//!   1. the file is the block, its placeholders filled per agent (`{store}`), an unknown
//!      `{…}` kept verbatim;
//!   2. an editor's save (a direct write) is the block on a following pass — no restart —
//!      and `{self}` is this agent's identity;
//!   3. an atomic save (a temp file renamed over) is seen too;
//!   4. precedence: the record's `system_prompt` beats the file; null brings it back;
//!   5. `{self}\n\n{howto}` in the file == the default block, byte for byte;
//!   6. the file deleted → the pass fails naming the path (and reflect's
//!      `system_prompt_file_error` says it); written again → the file once more, the error
//!      gone;
//!   7. a view the agent holds no line on → the pass fails with the unknown answer for the
//!      view, nothing of the file reaches the model; the line written into the agent's
//!      `can` → the file reads (the view cannot block it);
//!   8. a path with no `file_bridge_id` → the pass fails; `file_bridge_id` alone → the
//!      default block;
//!   9. a malformed value is refused at the write.
//!
//! Lines: the provider holds `memory` and `creds: get`, the chat `memory`, its `pf` line and
//! its provider line. A sibling `user_probe` holding only a `pf` line gets the unknown answer
//! from `creds`, and its `reflect` of `pf` lists only the verbs its line names.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::{all, call, is_unknown};
use fantastic_e2e::fixtures::passes::run_pass;
use fantastic_e2e::mocks::{Mock, Provider};
use fantastic_e2e::fixtures::{get, provider as provider_line, rec as record, sleep_ms, text_of, token_hex};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::path::Path;

pub const PROBE: Probe = Probe { id: "system_prompt_file", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const KEY_VAR: &str = "E2E_SPF_KEY";
/// The verbs the prompt loader sends a file view: its text and its changes.
const VIEW_VERBS: [&str; 2] = ["read", "watch"];
/// A file view's line on its bridge (the blueprint's `prompt_file` line).
const VIEW_ON_BRIDGE: [&str; 3] = ["read", "watch_path", "unwatch_path"];
const PATH: &str = "prompt.md";
/// A sibling `user_probe` under `rest` holding only a `pf` line.
const READER: &str = "pf_reader";

struct Env<'a> {
    hk: &'a HostKernel,
    stub: &'a Mock,
    work: &'a Path,
}

impl Env<'_> {
    async fn update(&self, aid: &str, fields: Value) -> Result<Value> {
        let mut p = json!({"type": "update_agent", "id": aid});
        p.as_object_mut().expect("a map").extend(fields.as_object().cloned().unwrap_or_default());
        Ok(self.hk.send(&self.hk.root_id, p).await?.data)
    }

    /// `src` sends `payload` to `target` AS ITSELF; the onward result.
    async fn via(&self, src: &str, target: &str, payload: Value) -> Result<Value> {
        let r = self.hk.send(src, json!({"type": "send", "target": target, "payload": payload})).await?;
        if r.get("sent").is_none() {
            return Ok(json!({"error": format!("relay {src} refused: {}", short(&r, 200)), "relay": true}));
        }
        Ok(fantastic_e2e::value::or_empty(&r["result"]))
    }

    /// One `send`; the system block the model got for it.
    async fn one_pass(&self) -> Result<String> {
        let before = self.stub.passes().len();
        // the pass is followed to its end (sends run in order, #865): a send made while the
        // last pass still runs queues behind it, and its `done` would end the next follow
        run_pass(self.hk, "ai", json!({"type": "send", "text": "go"}), 15.0).await?;
        let seen = self.stub.passes();
        if seen.len() <= before {
            return Ok("<no request>".into());
        }
        let i = seen[seen.len() - 1].body_or_empty()["instructions"].clone();
        Ok(if i.is_null() { "None".into() } else { text_of(&i) })
    }

    /// Passes until `pred(block)` (the watcher marks the text stale; a pass after that
    /// reads it again).
    async fn pass_until(&self, pred: impl Fn(&str) -> bool) -> Result<String> {
        let mut got = String::new();
        for _ in 0..12 {
            got = self.one_pass().await?;
            if pred(&got) {
                break;
            }
            // NO EVENT: the kernel's file watcher marks the text stale with no notice to
            // the run; the next pass is the read
            sleep_ms(250).await;
        }
        Ok(got)
    }

    async fn save(&self, text: &str) -> Result<()> {
        sleep_ms(300).await; // NO EVENT: one save per watcher burst (the watcher's debounce shows nowhere)
        std::fs::write(self.work.join(PATH), text)?;
        Ok(())
    }

    async fn failed_pass_quiet(&self) -> Result<(String, bool)> {
        let before = self.stub.passes().len();
        let out = run_pass(self.hk, "ai", json!({"type": "send", "text": "go"}), 15.0).await?;
        Ok((out.error.unwrap_or_default(), self.stub.passes().len() > before))
    }

    /// A pass that must fail loud: the send is acked (#795), its `failed` status names why
    /// (`error`), no model request.
    async fn failed_pass(&self, c: &mut Checks) -> Result<String> {
        let before = self.stub.passes().len();
        let out = run_pass(self.hk, "ai", json!({"type": "send", "text": "go"}), 15.0).await?;
        sleep_ms(300).await; // an ABSENCE window: no request reaches the model; no event says none came
        c.need(self.stub.passes().len() == before, "the model was not called on another block");
        Ok(out.error.unwrap_or_default())
    }

    async fn failed_until(&self, pred: impl Fn(&str) -> bool) -> Result<(String, bool)> {
        let mut r = (String::new(), false);
        for _ in 0..12 {
            r = self.failed_pass_quiet().await?;
            if pred(&r.0) {
                break;
            }
            // NO EVENT: the file watcher's view of the deletion shows nowhere; the next pass reads it
            sleep_ms(250).await;
        }
        Ok(r)
    }

    /// A `file_bridge` exposing `path` and its file view `view` of that path, a child
    /// holding its one line on the bridge (the blueprint's `prompt_file` record).
    async fn view_of(&self, c: &mut Checks, bridge: &str, view: &str, path: &str) -> Result<()> {
        let rec = self
            .hk
            .create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": bridge, "allow": [path]}))
            .await?;
        c.need(rec["id"] == bridge, format!("create {bridge}: {}", short(&rec, 200)));
        let rec = self
            .hk
            .create(json!({"parent_id": bridge, "handler_module": "file_bridge.tools", "id": view,
                           "view": "file", "bridge": bridge, "path": path, "display_name": path,
                           "can": {"$parent": call(&VIEW_ON_BRIDGE)}}))
            .await?;
        c.need(rec["id"] == view, format!("create {view}: {}", short(&rec, 200)));
        Ok(())
    }

    async fn reflect_error(&self) -> Result<Value> {
        Ok(self.hk.send("ai", json!({"type": "reflect"})).await?["system_prompt_file_error"].clone())
    }
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let stub = Mock::start(Provider::Responses, "stub-model").await?;
    let key = format!("spf-e2e-{}", token_hex(12));
    // the kernel's STORE reads it (env backend), never a record: handed to the kernel, not set here
    spec.env.push((KEY_VAR.to_string(), key.clone()));
    let work = oslayer::mkdtemp("e2e-system-prompt-file-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&Env { hk: &hk, stub: &stub, work: &work }, &key, &mut c).await;
    hk.close().await;
    stub.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(e: &Env<'_>, key: &str, c: &mut Checks) -> Result<()> {
    let hk = e.hk;
    let prompt = e.work.join(PATH);
    // the chat's lines: its store, the prompt view (read + watch), its provider
    let ai_can = json!({"memory": all(), "pf": call(&VIEW_VERBS), "ai_provider": provider_line()});

    // the key's ref, pinned to the stub's host; the provider holds the `creds` line
    let r = e.update("creds", json!({"refs": {"stub": {"host": e.stub.host(), "env": {"api_key": KEY_VAR}}}})).await?;
    c.need(r["updated"] == true, format!("creds: the stub ref: {}", short(&r, 200)));

    // the bridge exposes prompt.md; its file view `pf` of it reaches it by its one line
    std::fs::write(&prompt, "ROLE-ONE store={store} {nope}\n")?;
    e.view_of(c, "pf_fb", "pf", PATH).await?;
    // a sibling holding only a `pf` line (written after pf exists): no line on the key store
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": READER, "can": {"pf": call(&VIEW_VERBS)}}))
        .await?;
    c.need(rec["id"] == READER, format!("create {READER}: {}", short(&rec, 200)));
    let got = e.via(READER, "creds", json!({"type": "get", "ref": "stub"})).await?;
    c.need(is_unknown(&got, "creds") && !got.to_string().contains(key),
           format!("{READER} holds no `creds` line: the store answers it unknown: {}", short(&got, 200)));
    // its reflect of pf lists only the verbs its line names (`watch` is a file view's own declared verb)
    let got = e.via(READER, "pf", json!({"type": "reflect", "part": "docs"})).await?;
    let shown: Vec<String> = got["verbs"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    let mut shown_sorted = shown.clone();
    shown_sorted.sort();
    c.need(shown_sorted == VIEW_VERBS,
           format!("{READER}'s reflect of pf lists only its line's verbs: {shown_sorted:?} ({})",
                   if shown.is_empty() { short(&got, 200) } else { String::new() }));
    // the provider (endpoint, key) and the chat `ai` naming it: the file and its view are the chat's
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "responses_backend.tools", "id": "ai_provider",
                       "endpoint": e.stub.url(), "model": "stub-model",
                       "credentials": {"store": "creds", "ref": "stub"}, "memory_store_id": "memory",
                       "can": {"memory": all(), "creds": get()}}))
        .await?;
    c.need(rec["id"] == "ai_provider", format!("create ai_provider: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": "ai",
                       "provider_id": "ai_provider", "model": "stub-model", "memory_store_id": "memory",
                       "can": ai_can}))
        .await?;
    c.need(rec["id"] == "ai", format!("create ai: {}", short(&rec, 200)));
    let held = hk.send("ai", json!({"type": "reflect"})).await?["can"].clone();
    c.need(held["pf"] == call(&VIEW_VERBS), format!("ai's record holds exactly its pf line: {}", held["pf"]));

    // 9 · a malformed value is refused at the write
    for (field, v) in [("system_prompt_file", json!("")), ("system_prompt_file", json!({"bridge": "pf", "path": "p"})), ("file_bridge_id", json!(5))] {
        let r = e.update("ai", record(&[(field, v.clone())])).await?;
        c.need(r["reason"] == "bad_arg" && text_of(&r["error"]).contains(&format!("record field '{field}' must be")),
               format!("refused at the write: {field}={v} → {}", cut(&r.to_string(), 160)));
    }

    let default = e.one_pass().await?;
    c.need(default.contains("You are `ai`."), "nothing set: the default block");

    // 8 · a path with no file_bridge_id fails; file_bridge_id alone is the default
    e.update("ai", json!({"system_prompt_file": PATH})).await?;
    let r = e.failed_pass(c).await?;
    c.need(r.contains("no file_bridge_id"), format!("a path without file_bridge_id fails loud: {}", cut(&r, 200)));
    e.update("ai", json!({"system_prompt_file": null})).await?;
    e.update("ai", json!({"file_bridge_id": "pf"})).await?;
    let b = e.one_pass().await?;
    c.need(b.contains("You are `ai`."), "file_bridge_id alone: the default block");
    let r = e.update("ai", json!({"system_prompt_file": PATH})).await?;
    c.need(r["updated"] == true, format!("system_prompt_file set: {}", short(&r, 200)));

    // 1 · the file is the block; {store} filled, an unknown {…} kept
    let b = e.one_pass().await?;
    c.need(b == "ROLE-ONE store=memory {nope}\n", format!("the file is the block: {:?}", cut(&b, 120)));
    c.need(e.reflect_error().await?.is_null(), "no system_prompt_file_error while it reads");

    // 2 · an editor's save, live on a following pass; {self} filled
    e.save("ROLE-TWO {self}\n").await?;
    let b = e.pass_until(|s| s.starts_with("ROLE-TWO")).await?;
    c.need(b.starts_with("ROLE-TWO You are `ai`."), format!("an editor's save is live: {:?}", cut(&b, 120)));

    // 3 · an atomic save (temp + rename over)
    sleep_ms(300).await; // NO EVENT: a new watcher burst (the debounce shows nowhere)
    let tmp = e.work.join(".prompt.md.tmp");
    std::fs::write(&tmp, "ROLE-THREE\n")?;
    std::fs::rename(&tmp, &prompt)?;
    let b = e.pass_until(|s| s == "ROLE-THREE\n").await?;
    c.need(b == "ROLE-THREE\n", format!("an atomic save is live: {:?}", cut(&b, 120)));

    // 4 · precedence: record > file; null brings the file back
    e.update("ai", json!({"system_prompt": "RECORD"})).await?;
    let b = e.one_pass().await?;
    c.need(b == "RECORD", format!("the record's system_prompt beats the file: {:?}", cut(&b, 80)));
    e.update("ai", json!({"system_prompt": null})).await?;
    let b = e.one_pass().await?;
    c.need(b == "ROLE-THREE\n", format!("null: the file again: {:?}", cut(&b, 80)));

    // 5 · the default layout in placeholders IS the default block
    e.save("{self}\n\n{howto}").await?;
    let layout = e.pass_until(|s| s.contains("You are `ai`.")).await?;
    e.update("ai", json!({"system_prompt_file": null})).await?;
    let plain = e.one_pass().await?;
    c.need(layout == plain && plain.contains("You are `ai`."),
           format!("{{self}}\\n\\n{{howto}} == the default block ({} vs {} chars)", layout.chars().count(), plain.chars().count()));
    e.update("ai", json!({"system_prompt_file": PATH})).await?;

    // 6 · deleted → the pass fails + the error; written again → the file
    e.save("BACK\n").await?;
    e.pass_until(|s| s == "BACK\n").await?;
    sleep_ms(300).await; // NO EVENT: a new watcher burst (the debounce shows nowhere)
    std::fs::remove_file(&prompt)?;
    let (err, called) = e.failed_until(|s| s.contains("prompt.md")).await?;
    c.need(err.contains("prompt.md") && !called, format!("the file deleted: the pass fails loud: {}", cut(&json!({"error": err, "_called": called}).to_string(), 200)));
    let why = e.reflect_error().await?;
    c.need(text_of(&why).contains("prompt.md"), format!("reflect names why: {why}"));
    e.save("AGAIN\n").await?;
    let b = e.pass_until(|s| s == "AGAIN\n").await?;
    c.need(b == "AGAIN\n", format!("written again: the file once more: {:?}", cut(&b, 80)));
    c.need(e.reflect_error().await?.is_null(), "the error is gone once a read succeeds");

    // 7 · a view the AI holds no line on: nothing of the file is read
    std::fs::write(e.work.join("sealed.md"), "SECRET-ROLE\n")?;
    e.view_of(c, "sealed_fb", "pf_sealed", "sealed.md").await?;
    let can = hk.send("ai", json!({"type": "reflect"})).await?["can"].clone();
    c.need(can.get("pf_sealed").is_none(), "ai holds no line on pf_sealed");
    let r = e.update("ai", json!({"file_bridge_id": "pf_sealed", "system_prompt_file": "sealed.md"})).await?;
    c.need(r["updated"] == true, format!("ai names pf_sealed: {}", short(&r, 200)));
    let r = e.failed_pass(c).await?;
    c.need(r.contains("no agent 'pf_sealed'") && !r.contains("SECRET-ROLE"),
           format!("no line on the view: the pass fails with the unknown answer: {}", cut(&r, 200)));
    // the line written into the AI's own `can`: the file reads (the view cannot block)
    let mut can2 = ai_can.clone();
    can2["pf_sealed"] = call(&VIEW_VERBS);
    let r = e.update("ai", json!({"can": can2})).await?;
    c.need(r["updated"] == true, format!("ai's can gains the pf_sealed line: {}", short(&r, 200)));
    let b = e.pass_until(|s| s == "SECRET-ROLE\n").await?;
    c.need(b == "SECRET-ROLE\n", format!("with the line, the sealed file is the block: {:?}", cut(&b, 80)));
    Ok(())
}
