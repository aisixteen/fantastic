//! E138 headless_web — #560: a recorded `web` host listens in every mode.
//!
//! Why whole product: `fantastic --headless` is started in a folder a `canvas` run recorded and serves the page, the socket and a second route on one real host.
//!
//! After one `canvas` run (which records `web`, the canvas page and its socket leg),
//! `fantastic --headless` in the same folder serves them: the canvas page, a call through
//! the canvas's socket (`/canvas_root/ws`: the page's one call, `web_call`, here the
//! canvas's `state`), and a second agent's route (`static_files`) on the one host.

use fantastic_e2e::browser::export_probe::{after_mark, Headless};
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{http_get, Rig};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "headless_web", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// What a reflect answer must be: a map with an id and no error.
fn answered(v: &Value) -> bool {
    v.is_object() && v.get("error").is_none() && fantastic_e2e::value::truthy(&v["id"])
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // the first `canvas` records `web` and the canvas agents
    rig.start().await?;
    rig.stop().await;
    let nonce = format!("headless-{}", token_hex(16));
    std::fs::write(rig.proj.join("note.txt"), &nonce)?;
    rig.patch_host_agent("static_files", &json!({"allow": ["note.txt"]}))?;
    let (mut host, status, body) = Headless::serve(rig).await?;
    let res: Result<()> = async {
        info.insert("page".into(), json!([status, body.chars().take(80).collect::<String>()]));
        r.set("a1 headless serves the recorded web on its port", status == 200 && body.to_lowercase().contains("<html"));
        let st = rig.web_call("canvas_root", "canvas_root", json!({"type": "state"})).await?;
        // the socket's answer: the canvas's own state, its id under `canvas`
        let refl = if st.is_object() && st.get("error").is_none() { json!({"id": st["canvas"].clone()}) } else { st.clone() };
        info.insert("reflect_id".into(), refl.get("id").cloned().unwrap_or(Value::Null));
        r.set("a2 a declared route works: the canvas_ws socket", answered(&refl));
        let got = http_get(&format!("http://127.0.0.1:{}/static_files/file/note.txt", rig.port), 5.0).await;
        info.insert("note".into(), json!([got.0, got.1]));
        r.set("b1 a second agent's route on the same host", got == (200, nonce.clone()));
        let log = read_lossy(&rig.log);
        r.set("b2 the process is headless", !after_mark(&log).contains("fantastic: the canvas:"));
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
        assert!(answered(&json!({"id": "kernel"})));
        assert!(!answered(&json!({"id": "kernel", "error": "x"})));
        assert!(!answered(&json!({"error": "x"})));
        assert!(!answered(&json!("kernel")));
    }
}
