//! kernel/call_gate — the CALL GATE on `can` lines, over the wire. NO MODEL.
//!
//! A call passes only when the CALLER's own `can` holds a line covering `(target,
//! verb)` — or the target is in the caller's own tree (position, `call` only) — AND
//! every ancestor of the caller whose tree does not hold the target allows it too
//! (the cap; the root never caps). The target keeps no list: it can neither widen
//! nor block a call. A denial on a target the caller holds nothing on is the
//! UNKNOWN ANSWER, byte for byte the answer for a missing id (no side, no hint, no
//! ids); on a target it sees it is `not_allowed` naming the verb, field or create
//! part its lines lack. On the PACKAGED rust host, driven over `web_rest` — the
//! agents under test are `user_probe` agents whose `send` dispatches AS THEMSELVES,
//! so the caller is a real agent, not the REST leg:
//!
//!   1. one line on the caller: none → unknown, the same as a missing id; a line →
//!      passes, the target's record unchanged; one-way;
//!   2. LEVELS: `call: [reflect]` admits reflect only (another verb is `not_allowed`
//!      naming it); `call: [*]` every verb; `update` includes `call` on every verb;
//!   3. POSITION (own tree, no line), `$parent` (the parent needs a written line),
//!      siblings need a line, a line reaches the target's tree, THE WRITER SUBSET
//!      (`rest` hands out only what its written lines hold), and THE CAP (a line an
//!      ancestor that does not hold the target lacks is refused at the write, #918);
//!   4. the REST leg is an agent too: a verb its line on a target lacks →
//!      `not_allowed` naming the verb, a create on the root it holds no `create` line
//!      on → `not_allowed` naming `handler_module`;
//!   5. NEVER UPWARD: an agent cannot write its own `can` (`not_allowed` naming
//!      `can`), nor its parent's record (unknown: it holds nothing there);
//!   6. a line's shape is checked at the write (`invalid_meta`); a line naming a
//!      missing id, written by an agent, is the unknown answer for that id;
//!   7. IDS ARE REUSABLE: a deleted id's lines go with it (#918), a new line on an
//!      absent id is refused, a re-created id is reached only by a new line, and a
//!      delete takes the whole subtree.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::{all, call, is_not_allowed, is_unknown};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{or_empty, same, short, sorted_json, truthy};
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
    for (aid, parent) in [("a", "rest"), ("b", "rest"), ("c", "a")] {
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
    let b_before = sorted_json(&g.rec("b").await?);
    g.setg(c, "a", json!({"b": call(&["reflect"])})).await?;
    let r = g.via("a", "b", json!({"type": "reflect"})).await?;
    c.need(allowed(&r) && r["id"] == "b", format!("a's line → a→b reflect passes: {}", short(&r, 120)));
    c.need(sorted_json(&g.rec("b").await?) == b_before,
           "the target's record is byte-equal before and after (it can neither widen nor block)");
    let r = g.via("b", "a", json!({"type": "reflect"})).await?;
    c.need(refused(&r, "a"), format!("the line is one-way: b→a refused: {}", short(&r, 200)));

    // 2 · levels
    let r = g.via("a", "b", json!({"type": "inquiries"})).await?;
    c.need(is_not_allowed(&r, "inquiries"), format!("call: [reflect] does not cover inquiries, named back: {}", short(&r, 200)));
    g.setg(c, "a", json!({"b": all()})).await?;
    let r = g.via("a", "b", json!({"type": "inquiries"})).await?;
    c.need(allowed(&r) && r.get("inquiries").is_some(), format!("call: [*] covers every verb: {}", short(&r, 120)));
    g.setg(c, "a", json!({"b": {"update": []}})).await?;
    let r = g.via("a", "b", json!({"type": "inquiries"})).await?;
    c.need(allowed(&r) && r.get("inquiries").is_some(), format!("update includes call on every verb: {}", short(&r, 120)));

    // 3 · position, $parent, siblings, the cap
    g.setg(c, "a", json!({})).await?;
    let r = g.via("a", "c", json!({"type": "inquiries"})).await?;
    c.need(allowed(&r) && r.get("inquiries").is_some(), format!("position: a→c (its child) passes with no line: {}", short(&r, 120)));
    let r = g.via("c", "a", json!({"type": "inquiries"})).await?;
    c.need(refused(&r, "a"), format!("the parent is not reached by position: c→a refused: {}", short(&r, 200)));
    g.setg(c, "c", json!({"$parent": call(&["inquiries"])})).await?;
    let r = g.via("c", "a", json!({"type": "inquiries"})).await?;
    c.need(allowed(&r) && r.get("inquiries").is_some(), format!("c's $parent line → c→a inquiries passes: {}", short(&r, 120)));
    let r = g.via("c", "a", json!({"type": "reflect"})).await?;
    c.need(allowed(&r) && r["id"] == "a", format!("reflect passes on any hold: c→a reflect: {}", short(&r, 120)));
    let r = g.via("b", "c", json!({"type": "reflect"})).await?;
    c.need(refused(&r, "c"), format!("a sibling's child is not reached: b→c refused: {}", short(&r, 200)));
    g.setg(c, "b", json!({"a": call(&["reflect"])})).await?;
    let r = g.via("b", "c", json!({"type": "reflect"})).await?;
    c.need(allowed(&r) && r["id"] == "c", format!("a line reaches the target's tree: b→c reflect: {}", short(&r, 120)));
    let r = g.write_can("c", json!({OUTSIDER: all()})).await?;
    c.need(r["reason"] == "not_allowed" && r["arg"] == "can",
           format!("the writer subset: rest holds only reflect on {OUTSIDER}, so it cannot hand out call: [*] there: {}", short(&r, 200)));
    let r = g.write_can("c", json!({OUTSIDER: call(&["reflect"])})).await?;
    c.need(r["reason"] == "not_allowed" && r["arg"] == "can"
               && r["error"].as_str().is_some_and(|e| e.contains(&format!("'a' holds no line on '{OUTSIDER}'"))),
           format!("the cap: a holds no line on {OUTSIDER}, so rest cannot hand c one: {}", short(&r, 200)));
    let r = g.via("c", OUTSIDER, json!({"type": "reflect"})).await?;
    c.need(refused(&r, OUTSIDER), format!("and c's call on {OUTSIDER} is refused: {}", short(&r, 200)));
    g.setg(c, "a", json!({OUTSIDER: call(&["reflect"])})).await?;
    let r = g.write_can("c", json!({OUTSIDER: call(&["reflect"])})).await?;
    c.need(r["updated"] == true,
           format!("once a holds it, rest hands c reflect on {OUTSIDER} (it holds it through the root line): {}", short(&r, 200)));
    let r = g.via("c", OUTSIDER, json!({"type": "reflect"})).await?;
    c.need(allowed(&r) && r["id"] == OUTSIDER, format!("once a holds it too, c→{OUTSIDER} passes: {}", short(&r, 120)));

    // 4 · the REST leg is an agent too
    let r = hk.send(OUTSIDER, json!({"type": "list"})).await?;
    c.need(is_not_allowed(&r, "list"), format!("REST → {OUTSIDER} list (reflect line only) → not_allowed list: {}", short(&r, 200)));
    let r = hk.send("kernel", json!({"type": "create_agent", "parent_id": root, "id": "x", "handler_module": USER})).await?;
    let x = g.rec("x").await?;
    c.need(is_not_allowed(&r, "handler_module") && !truthy(&x),
           format!("REST creates on the root with no create line there → not_allowed: {}", short(&r, 200)));

    // 5 · never upward
    let before = g.rec("a").await?["can"].clone();
    let r = g.via("a", "kernel", json!({"type": "update_agent", "id": "a", "can": {OUTSIDER: all()}})).await?;
    c.need(is_not_allowed(&r, "can"), format!("a's update_agent of its own can (via the root) → not_allowed can: {}", short(&r, 200)));
    let r2 = g.via("a", "a", json!({"type": "update_agent", "id": "a", "can": {OUTSIDER: all()}})).await?;
    c.need(r2["reason"] == "not_here" && r2["updated"] != true,
           format!("a's update_agent sent to itself is refused not_here: {}", short(&r2, 200)));
    let now = g.rec("a").await?["can"].clone();
    c.need(same(&now, &before), format!("a's can is unchanged: {now}"));
    let r = g.via("a", OUTSIDER, json!({"type": "list"})).await?;
    c.need(is_not_allowed(&r, "list"), format!("and the line it tried to write stays absent: {}", short(&r, 160)));
    let r = g.via("a", "kernel", json!({"type": "update_agent", "id": "rest", "description": "x"})).await?;
    c.need(refused(&r, "rest"), format!("a cannot write its parent's record: {}", short(&r, 200)));

    // 6 · a line's shape, checked at the write: a line the verb's schema cannot parse
    // is `bad_arg` (the argument check); a well-formed line the model does not allow
    // is `invalid_meta`
    for (can, what, text, reason) in [
        (json!({"$bogus": all()}), "an unknown $ key", None, "invalid_meta"),
        (json!({"*": all()}), "a wildcard target", None, "invalid_meta"),
        (json!({"b2": 5}), "a level that is not a map", None, "bad_arg"),
        (json!({"a": {"call": "x"}}), "a call level that is not a list", None, "bad_arg"),
        (json!({"a": {"call": ["x"], "update": []}}), "two levels on one target", None, "bad_arg"),
        (json!({"$parent": {"update": []}}), "$parent at a level other than call", None, "invalid_meta"),
        (json!({"g1|x": all()}), "a peer target", Some("peer target"), "invalid_meta"),
    ] {
        let before_b = g.rec("b").await?["can"].clone();
        let r = g.write_can("b", can).await?;
        let after_b = g.rec("b").await?["can"].clone();
        let text_ok = text.is_none_or(|t: &str| r["error"].as_str().unwrap_or("").contains(t));
        c.need(r["reason"] == reason && text_ok && same(&after_b, &before_b),
               format!("can {what} → {reason}, b's can unchanged: {}", short(&r, 200)));
    }
    let r = g.write_can("b", json!({"nobody_here": all()})).await?;
    c.need(is_unknown(&r, "nobody_here"),
           format!("a line naming a missing id, written by an agent → unknown for that id: {}", short(&r, 200)));

    // 7 · ids are reusable
    g.setg(c, "a", json!({"b": call(&["reflect"])})).await?;
    let r = hk.send(root, json!({"type": "delete_agent", "id": "b"})).await?;
    c.need(r["deleted"] == true, format!("delete b: {}", short(&r, 160)));
    let can_a = g.rec("a").await?["can"].clone();
    c.need(can_a.get("b").is_none(), format!("a's line on b goes with b's delete: {can_a}"));
    let r = g.write_can("c", json!({"b": all()})).await?;
    c.need(is_unknown(&r, "b"), format!("a new line on the absent b is refused, unknown: {}", short(&r, 200)));
    let r = hk.create(json!({"parent_id": "rest", "handler_module": USER, "id": "b"})).await?;
    c.need(r["id"] == "b", format!("re-create b (no grant): {}", short(&r, 120)));
    let r = g.via("a", "b", json!({"type": "reflect"})).await?;
    c.need(refused(&r, "b"), format!("the re-created b is not reached by a's old line: {}", short(&r, 120)));
    g.setg(c, "a", json!({"b": call(&["reflect"])})).await?;
    let r = g.via("a", "b", json!({"type": "reflect"})).await?;
    c.need(allowed(&r) && r["id"] == "b", format!("a new line reaches the re-created b: {}", short(&r, 120)));
    let r = hk.send(root, json!({"type": "delete_agent", "id": "a"})).await?;
    c.need(r["deleted"] == true, format!("delete a (and its child c): {}", short(&r, 160)));
    c.need(g.rec("c").await? == json!({}), "c went with its parent");
    Ok(())
}
