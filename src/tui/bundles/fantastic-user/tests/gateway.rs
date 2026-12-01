//! The `user` bundle against a real in-memory kernel (the real gate, the real
//! secret marks). The fakes: a canvas whose `web_call {type: "state"}` answers fixed
//! cells, and an echo agent that answers with what it was given.

use async_trait::async_trait;
use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    bundle::{BundleError, Handler},
    AgentId, BundleRegistry, Item, Kernel, Reply,
};
use fantastic_user::{UserBundle, HANDLER_MODULE};
use serde_json::{json, Value};
use std::sync::Arc;

fantastic_kernel::stand_in_verbs!(canvas_verbs {
    WebCall "web_call" { payload: serde_json::Value },
});

/// A canvas whose state holds three cells: `near` at the origin, `far` away, `hidden_one`
/// hidden next to `near`.
struct Canvas;

#[async_trait]
impl Handler for Canvas {
    type Call = canvas_verbs::Call;
    fn name(&self) -> &str {
        "canvas"
    }
    fn man(&self) -> &'static str {
        "A test stand-in canvas that answers its state."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        canvas_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        canvas_verbs::dynamic_verbs(agent)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let place = |x: i32, y: i32, hidden: bool| json!({"x": x, "y": y, "w": 100, "h": 50, "hidden": hidden, "min": false, "max": false, "pin": false});
        Ok(Some(match call {
            canvas_verbs::Call::WebCall(w) if w.payload["type"] == "state" => json!({
                "canvas": id.as_str(),
                "cells": [
                    {"id": "far", "display_name": "far", "handler_module": "x.tools", "place": place(500, 500, false)},
                    {"id": "near", "display_name": "Near", "handler_module": "x.tools", "place": place(0, 0, false)},
                    {"id": "hidden_one", "display_name": "h", "handler_module": "x.tools", "place": place(103, 0, true)},
                ],
            }),
            canvas_verbs::Call::WebCall(_) => json!({"error": "no such type", "reason": "unhandled"}),
            canvas_verbs::Call::Reflect(_) => json!({"id": id.as_str(), "sentence": "a canvas"}),
        }))
    }
}

fantastic_kernel::stand_in_verbs!(echo_verbs { Ping "ping" {}, Wait "wait" { wait_s: f64 } });

/// Echo: the payload it was called with. Only `user` may call it.
struct Echo;

#[async_trait]
impl Handler for Echo {
    type Call = echo_verbs::Call;
    fn name(&self) -> &str {
        "echo"
    }
    fn man(&self) -> &'static str {
        "A test stand-in that answers with what it was given."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        echo_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        echo_verbs::dynamic_verbs(agent)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({"echo": call.payload()})))
    }
}

fantastic_kernel::stand_in_verbs!(relay_verbs { Relay "relay" { to: String, inner: serde_json::Value } });

/// A LEG: what arrives at it is sent onward from its own handler, as the leg —
/// the way a wire call reaches the host (a call to the leg, which sends on).
struct Relay;

#[async_trait]
impl Handler for Relay {
    type Call = relay_verbs::Call;
    fn name(&self) -> &str {
        "relay"
    }
    fn man(&self) -> &'static str {
        "A test stand-in leg that sends what it is given onward."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        relay_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        relay_verbs::dynamic_verbs(agent)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let relay_verbs::Call::Relay(r) = call else {
            return Ok(Some(json!({"id": id.as_str(), "sentence": "a leg"})));
        };
        let item = Item::new(AgentId::from(r.to.as_str()), r.inner);
        Ok(Some(fantastic_kernel::test_support::settled(&Arc::clone(k), vec![item]).await.remove(0).result))
    }
}

/// The shell: a send from outside every agent (ungated).
async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(&Arc::clone(k), vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

/// What a TAB does: its call reaches the leg, which sends it on to `user`.
async fn tab(k: &Arc<Kernel>, payload: Value) -> Value {
    op(
        k,
        "leg",
        json!({"type": "relay", "to": "user", "inner": payload}),
    )
    .await
}

/// root ─ leg · echo · user {main (the main canvas), side (another canvas)}.
async fn setup() -> Arc<Kernel> {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, UserBundle::default());
    reg.register("canvas.tools", Canvas);
    reg.register("echo.tools", Echo);
    reg.register("plain.tools", Echo);
    reg.register("relay.tools", Relay);
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().unwrap().id.0.clone();
    let mk = |id: &str, parent: &str, hm: &str, extra: Value| {
        let mut p =
            json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": hm});
        p.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        p
    };
    for p in [
        mk(
            "leg",
            &root,
            "relay.tools",
            json!({"can": {"user": {"call": ["*"]}}}),
        ),
        mk(
            "echo",
            &root,
            "echo.tools",
            json!({}),
        ),
        mk(
            "user",
            &root,
            HANDLER_MODULE,
            json!({"can": {"echo": {"call": ["*"]}}}),
        ),
        // the canvases sit under `user`: it reaches them by position
        mk("main", "user", "canvas.tools", json!({"main": true})),
        mk("side", "user", "canvas.tools", json!({})),
    ] {
        let r = op(&k, &root, p.clone()).await;
        assert!(r.get("error").is_none(), "{p}: {r}");
    }
    k
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_path_verb_names_the_running_fantastic_as_fantastic() {
    // #216: the menu tile for `fantastic` must not depend on PATH. Put a DIFFERENT
    // executable named `fantastic` first on PATH; `executables.fantastic` must still
    // be the running binary (`self`).
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("fgw_fake_fantastic_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake = dir.join("fantastic");
    std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let mut new_path = std::ffi::OsString::from(&dir);
    new_path.push(":");
    new_path.push(&old_path);
    std::env::set_var("PATH", &new_path);

    let k = setup().await;
    let r = op(&k, "user", json!({"type": "path", "rescan": true})).await;

    std::env::set_var("PATH", &old_path);
    let _ = std::fs::remove_dir_all(&dir);

    let me = r["self"].as_str().unwrap_or_default().to_string();
    assert!(!me.is_empty(), "path reply names self: {r}");
    assert_ne!(me, fake.to_string_lossy(), "self must be the running binary: {r}");
    assert_eq!(
        r["executables"]["fantastic"].as_str(),
        Some(me.as_str()),
        "executables.fantastic must be the running binary, not the PATH copy: {r}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn around_answers_the_cells_of_a_canvas_near_a_point_nearest_first() {
    let k = setup().await;
    let ids = |r: &Value| -> Vec<String> {
        r["members"]
            .as_array()
            .unwrap_or_else(|| panic!("{r}"))
            .iter()
            .filter_map(|m| m["id"].as_str().map(str::to_string))
            .collect()
    };
    // the main canvas by default: the cells within the radius, nearest first, hidden ones too
    let r = tab(&k, json!({"type": "around", "x": 102, "y": 25, "radius": 10})).await;
    assert_eq!(r["canvas"], "main", "{r}");
    assert_eq!(ids(&r), vec!["hidden_one", "near"], "{r}");
    assert_eq!(
        r["members"][1],
        json!({"id": "near", "display_name": "Near", "handler_module": "x.tools",
            "place": {"x": 0, "y": 0, "w": 100, "h": 50, "hidden": false, "min": false, "max": false, "pin": false}}),
        "{r}"
    );
    // a canvas named: its own cells
    let r = tab(&k, json!({"type": "around", "canvas": "side", "x": 520, "y": 520, "radius": 1})).await;
    assert_eq!(r["canvas"], "side", "{r}");
    assert_eq!(ids(&r), vec!["far"], "{r}");
    // nothing near: no member
    let r = tab(&k, json!({"type": "around", "x": 5000, "y": 5000, "radius": 5})).await;
    assert_eq!(r["members"], json!([]), "{r}");
    // an agent that is no canvas answers its refusal
    let r = tab(&k, json!({"type": "around", "canvas": "echo", "x": 0, "y": 0, "radius": 5})).await;
    assert!(r.get("error").is_some(), "{r}");
    let r = tab(&k, json!({"type": "around", "theme": "mobile", "x": 50, "y": 25, "radius": 10})).await;
    assert_eq!((r["reason"].as_str(), r["arg"].as_str()), (Some("bad_arg"), Some("theme")), "an unknown argument is refused: {r}");
    let r = tab(&k, json!({"type": "around", "x": "a", "y": 0, "radius": 5})).await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shell_reaches_user_and_user_answers_its_own_verbs() {
    let k = setup().await;
    // the shell (no origin): its inquiries and its reflect
    let r = op(&k, "user", json!({"type": "inquiries"})).await;
    assert!(r.get("inquiries").is_some(), "{r}");
    let r = op(&k, "user", json!({"type": "reflect"})).await;
    assert_eq!(r["handler_module"], HANDLER_MODULE, "{r}");
    assert!(
        r["verbs"].get("around").is_some() && r["verbs"].get("inquiry").is_some(),
        "a reflect renders the declared verbs: {r}"
    );
}

fn why(r: &Value) -> (Option<&str>, Option<&str>) {
    (r["reason"].as_str(), r["arg"].as_str())
}

#[tokio::test(flavor = "multi_thread")]
async fn every_verb_of_user_is_checked_by_its_declaration() {
    let k = setup().await;
    let r = op(&k, "user", json!({"type": "zzz_nope"})).await;
    assert_eq!(r["reason"], "unhandled", "{r}");
    for v in fantastic_user::verbs::VERBS.iter().map(|v| v.name).chain(["reflect"]) {
        assert!(r["error"].as_str().unwrap().contains(v), "{v} in {r}");
    }
    for v in fantastic_user::verbs::VERBS {
        let r = op(&k, "user", json!({"type": v.name, "zzz_unknown": 1})).await;
        assert_eq!(why(&r), (Some("bad_arg"), Some("zzz_unknown")), "{}: {r}", v.name);
    }
    // a verb's required argument missing is refused by its name
    for v in fantastic_user::verbs::VERBS {
        let required: Vec<String> = fantastic_kernel::verbs::args(v.schema())
            .into_iter()
            .filter(|a| a.required)
            .map(|a| a.name)
            .collect();
        if required.is_empty() {
            continue;
        }
        let r = op(&k, "user", json!({"type": v.name})).await;
        assert_eq!(r["reason"], "missing_arg", "{}: {r}", v.name);
        assert!(required.iter().any(|n| r["arg"] == json!(n)), "{}: {r}", v.name);
    }
    // wrongly typed, never coerced
    for (p, arg) in [
        (json!({"type": "around", "x": 1, "y": 2, "radius": 0}), "radius"),
        (json!({"type": "around", "x": 1, "y": 2, "radius": 5, "canvas": 3}), "canvas"),
        (json!({"type": "path", "rescan": "yes"}), "rescan"),
        (json!({"type": "inquiry", "text": "q", "kind": "poll"}), "kind"),
        (json!({"type": "inquiries", "asker": 3}), "asker"),
        (json!({"type": "answer_inquiry", "re": 1, "answer": 3}), "answer"),
        (json!({"type": "answer_inquiry", "re": 1, "answer": ""}), "answer"),
        (json!({"type": "import_subtree", "path": "x", "parent_id": "p", "approve": "true"}), "approve"),
    ] {
        let r = op(&k, "user", p.clone()).await;
        assert_eq!(why(&r), (Some("bad_arg"), Some(arg)), "{p}: {r}");
    }
    // the record declares no field of the caller's
    let root = k.root().unwrap().id.0.clone();
    for p in [
        json!({"type": "update_agent", "id": "user", "stray": 1}),
    ] {
        let r = op(&k, &root, p.clone()).await;
        assert_eq!(r["reason"], "bad_arg", "{p}: {r}");
    }
    // an answer to a question nobody asked is not found
    let r = op(&k, "user", json!({"type": "answer_inquiry", "re": 99, "answer": "yes"})).await;
    assert_eq!(r["reason"], "not_found", "{r}");
}
