//! kernel/call_gate — the CALL GATE on `can` lines, as the packaged host answers it. NO MODEL.
//!
//! Why whole product: the gate's answers are read as the packaged host returns them over REST, byte for byte (unknown answer versus `not_allowed`); the rule table is in the kernel's units.
//!
//! A call passes only when the CALLER's own `can` holds a line covering `(target,
//! verb)` — or the target is in the caller's own tree — AND every ancestor of the
//! caller whose tree does not hold the target allows it too. A denial on a target the
//! caller holds nothing on is the UNKNOWN ANSWER, byte for byte the answer for a
//! missing id; on a target it sees it is `not_allowed` naming the verb or create part
//! its lines lack. The table of rules (levels, `$parent`, siblings, the writer subset,
//! the cap, never upward, the line shape at the write, ids reusable) is checked in
//! `fantastic-kernel`'s unit tests (`send/wire_tests.rs`). This probe keeps the two
//! answers over the REST leg of the packaged rust host, whose agents are `user_probe`
//! agents whose `send` dispatches AS THEMSELVES:
//!
//!   1. no line on the caller → the unknown answer, byte-identical to a missing id; a
//!      line → the call passes;
//!   2. the REST leg is an agent too: a verb its line on a target lacks →
//!      `not_allowed` naming the verb, a create on the root it holds no `create` line
//!      on → `not_allowed` naming `handler_module`.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::{call, is_not_allowed, is_unknown};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{or_empty, same, short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "call_gate", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const USER: &str = "user_probe.tools";
/// The OUTSIDER: the seeded record store at the root, outside `rest`'s tree. `rest`
/// holds only `reflect` on it (through its line on the root).
const OUTSIDER: &str = "records";
const MISSING: &str = "no_such_id";

struct Gate<'a> {
    hk: &'a HostKernel,
    root: String,
}

impl Gate<'_> {
    /// `aid`'s record as `rest` sees it; `{}` on the unknown answer.
    async fn rec(&self, aid: &str) -> Result<Value> {
        let r = self.hk.send(aid, json!({"type": "reflect"})).await?;
        Ok(if !r.is_object() || is_unknown(&r, aid) { json!({}) } else { r.data.clone() })
    }

    /// `rest` writes `aid`'s WHOLE `can`.
    async fn write_can(&self, aid: &str, can: Value) -> Result<Value> {
        Ok(self.hk.send(&self.root, json!({"type": "update_agent", "id": aid, "can": can})).await?.data)
    }

    async fn setg(&self, c: &mut Checks, aid: &str, can: Value) -> Result<()> {
        let r = self.write_can(aid, can.clone()).await?;
        if r["updated"] != true {
            println!("  BAD setup {aid}.can: {}", short(&r, 200));
            c.fail(format!("setup: update_agent {aid}.can={can}: {}", short(&r, 200)));
        }
        Ok(())
    }

    /// `src` sends `payload` to `target` AS ITSELF; the onward result.
    async fn via(&self, src: &str, target: &str, payload: Value) -> Result<Value> {
        let r = self.hk.send(src, json!({"type": "send", "target": target, "payload": payload})).await?;
        if r.get("sent").is_none() {
            return Ok(json!({"error": format!("relay {src} refused: {}", short(&r, 200)), "relay": true}));
        }
        Ok(or_empty(&r["result"]))
    }

    async fn same_as_missing(&self, c: &mut Checks, src: &str, target: &str, payload: Value) -> Result<()> {
        let got = self.via(src, target, payload.clone()).await?;
        let mut miss = self.via(src, MISSING, payload).await?;
        if let Some(e) = miss["error"].as_str().map(str::to_string) {
            miss["error"] = json!(e.replace(&format!("'{MISSING}'"), &format!("'{target}'")));
        }
        c.need(same(&got, &miss), format!("{src}→{target} denial is byte-identical to a missing id: {got} vs {miss}"));
        Ok(())
    }
}

fn refused(r: &Value, target: &str) -> bool {
    is_unknown(r, target) && !truthy(&r["relay"])
}

fn allowed(r: &Value) -> bool {
    r.get("error").is_none() && r.get("reason").is_none()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-call-gate-")?;
    let mut c = Checks::new();
    let out = async {
        let mut hk = HostKernel::boot(&spec, &work).await?;
        let r = steps(&Gate { hk: &hk, root: hk.root_id.clone() }, &mut c).await;
        hk.close().await;
        r
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(g: &Gate<'_>, c: &mut Checks) -> Result<()> {
    let hk = g.hk;
    let root = g.root.as_str();
    for (aid, parent) in [("a", "rest"), ("b", "rest")] {
        let r = hk.create(json!({"parent_id": parent, "handler_module": USER, "id": aid})).await?;
        c.need(r["id"] == aid, format!("create {aid} under {parent}: {}", short(&r, 160)));
        let can = g.rec(aid).await?["can"].clone();
        c.need(!truthy(&can), format!("a new agent holds no lines: {aid}.can={can}"));
    }

    // 1 · one line, on the caller
    let r = g.via("a", "a", json!({"type": "reflect"})).await?;
    c.need(allowed(&r) && r["id"] == "a", format!("own tree: a→a reflect passes: {}", short(&r, 120)));
    let r = g.via("a", "b", json!({"type": "reflect"})).await?;
    c.need(refused(&r, "b"), format!("no line → the unknown answer: {}", short(&r, 200)));
    g.same_as_missing(c, "a", "b", json!({"type": "reflect"})).await?;
    g.setg(c, "a", json!({"b": call(&["reflect"])})).await?;
    let r = g.via("a", "b", json!({"type": "reflect"})).await?;
    c.need(allowed(&r) && r["id"] == "b", format!("a's line → a→b reflect passes: {}", short(&r, 120)));

    // 2 · the REST leg is an agent too
    let r = hk.send(OUTSIDER, json!({"type": "list"})).await?;
    c.need(is_not_allowed(&r, "list"), format!("REST → {OUTSIDER} list (reflect line only) → not_allowed list: {}", short(&r, 200)));
    let r = hk.send("kernel", json!({"type": "create_agent", "parent_id": root, "id": "x", "handler_module": USER})).await?;
    let x = g.rec("x").await?;
    c.need(is_not_allowed(&r, "handler_module") && !truthy(&x),
           format!("REST creates on the root with no create line there → not_allowed: {}", short(&r, 200)));

    Ok(())
}
