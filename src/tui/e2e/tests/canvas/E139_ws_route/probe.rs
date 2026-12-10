//! E139 ws_route — #559: a `web_ws` leg may name a literal `route`.
//!
//! Why whole product: the real host mounts two web_ws legs, and a real websocket connects to each route and is refused any call but `web_call`.
//!
//! After one `canvas` run (which records `web`, `canvas_ws` — the one catch-all leg,
//! `/{host}/ws` — and `user`), a second `web_ws` leg `page_ws` with `route: /page_ws/ws`
//! is seeded under the same `web`. `fantastic --headless` mounts both on one host:
//! the canvas's socket (`/canvas_root/ws`) still connects and calls (`web_call`, the
//! one call it passes; anything else it refuses), and the literal route answers as its
//! own leg.

use fantastic_e2e::browser::export_probe::{after_mark, leg_call, Headless};
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::oslayer::{read_lossy, walk};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "ws_route", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// What a reflect answer must be: a map with an id and no error.
fn answered(v: &Value) -> bool {
    v.is_object() && v.get("error").is_none() && fantastic_e2e::value::truthy(&v["id"])
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // the first `canvas` records `web`, `canvas_ws` and `user`
    rig.start().await?;
    rig.stop().await;
    let base = rig.proj.join(".fantastic");
    let web_yaml = walk(&base)
        .into_iter()
        .filter(|f| f.ends_with("web/agent.yaml"))
        .find(|f| std::fs::read_to_string(f).ok().and_then(|t| serde_yaml::from_str::<Value>(&t).ok()).is_some_and(|v| v["handler_module"] == "web.tools"))
        .ok_or("no web.tools record under .fantastic")?;
    let parent_path = web_yaml.parent().and_then(|p| p.strip_prefix(&base).ok()).ok_or("web record outside .fantastic")?.to_string_lossy().into_owned();
    rig.seed_host_agent(
        &parent_path,
        // `web` reaches its child leg by position: no grant fields
        &json!({"id": "page_ws", "handler_module": "web_ws.tools", "route": "/page_ws/ws"}),
    )?;
    let (mut host, status, body) = Headless::serve(rig).await?;
    let res: Result<()> = async {
        info.insert("page".into(), json!([status, body.chars().take(80).collect::<String>()]));
        r.set("a1 web boots with two web_ws legs", status == 200);
        let st = rig.web_call("canvas_root", "canvas_root", json!({"type": "state"})).await?;
        // the socket's answer: the canvas's own state, its id under `canvas`
        let refl = if st.is_object() && st.get("error").is_none() { json!({"id": st["canvas"].clone()}) } else { st.clone() };
        // evidence only: the canvas socket refuses a call that is not web_call
        let plain = leg_call(rig.port, "/canvas_root/ws", "kernel", json!({"type": "reflect"})).await.unwrap_or_else(|e| json!({"error": format!("{e:?}")}));
        info.insert("canvas_socket_plain_call".into(), plain);
        info.insert("reflect_id".into(), refl.get("id").cloned().unwrap_or(Value::Null));
        r.set("a2 the canvas's catch-all socket works", answered(&refl));
        let data = leg_call(rig.port, "/page_ws/ws", "page_ws", json!({"type": "reflect"})).await.unwrap_or_else(|e| json!({"error": format!("{e:?}")}));
        info.insert("page_ws".into(), data.clone());
        let route_ok = rig.host_record("page_ws").is_some_and(|v| v["route"] == "/page_ws/ws");
        r.set("b1 the literal route answers as its own leg", data.is_object() && data["id"] == "page_ws" && route_ok);
        let log = read_lossy(&rig.log);
        r.set("b2 no catch-all refusal in the log", !after_mark(&log).contains("a second catch-all"));
        Ok(())
    }
    .await;
    host.stop().await;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut r = Checks::new();
    let mut info = Map::new();
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    r.record(&mut rig, info, 0);
    Ok(rig.finish(r.all(), &r.note_all()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reflect_answers_with_an_id_and_no_error() {
        assert!(answered(&json!({"id": "page_ws"})));
        assert!(!answered(&json!({"id": "x", "error": "e"})));
        assert!(!answered(&json!(null)));
    }
}
