//! E138 headless_web — #560: a recorded `web` host listens in every mode. A case of the
//! group its own folder hosts (#925, `probe.rs`).
//!
//! Why whole product: `fantastic --headless` is started in a folder a `canvas` run recorded and serves the page, the socket and a second route on one real host.
//!
//! After one `canvas` run (which records `web`, the canvas page and its socket leg),
//! `fantastic --headless` in the same folder serves them: the canvas page, a call through
//! the canvas's socket (`/canvas_root/ws`: here the canvas's
//! `state`), and a second agent's route (`static_files`) on the one host.

use fantastic_e2e::browser::export_probe::after_mark;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{http_get, Rig};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// What a reflect answer must be: a map with an id and no error.
fn answered(v: &Value) -> bool {
    v.is_object() && v.get("error").is_none() && fantastic_e2e::value::truthy(&v["id"])
}

/// E138's part of the group's launch, after the first `canvas` run and with the host stopped:
/// `note.txt` holds a fresh nonce and `static_files` allows it. Returns the nonce.
///
/// # Errors
/// The file or the record cannot be written.
pub fn seed(rig: &Rig) -> Result<String> {
    let nonce = format!("headless-{}", token_hex(16));
    std::fs::write(rig.proj.join("note.txt"), &nonce)?;
    rig.patch_host_agent("static_files", &json!({"allow": ["note.txt"]}))?;
    Ok(nonce)
}

/// The case on the group's one `--headless` host: `page` is the canvas page's answer while the
/// host came up (`(status, body)`), `nonce` what [`seed`] wrote.
///
/// # Errors
/// A call could not be made (the socket, the time).
pub async fn case(rig: &Rig, page: &(u16, String), nonce: &str, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let (status, body) = (page.0, &page.1);
    info.insert("page".into(), json!([status, body.chars().take(80).collect::<String>()]));
    r.set("E138: a1 headless serves the recorded web on its port", status == 200 && body.to_lowercase().contains("<html"));
    let st = rig.page_call("canvas_root", "canvas_root", json!({"type": "state"})).await?;
    // the socket's answer: the canvas's own state, its id under `canvas`
    let refl = if st.is_object() && st.get("error").is_none() { json!({"id": st["canvas"].clone()}) } else { st.clone() };
    info.insert("reflect_id".into(), refl.get("id").cloned().unwrap_or(Value::Null));
    r.set("E138: a2 a declared route works: the canvas_ws socket", answered(&refl));
    let got = http_get(&format!("http://127.0.0.1:{}/static_files/file/note.txt", rig.port), 5.0).await;
    info.insert("note".into(), json!([got.0, got.1]));
    r.set("E138: b1 a second agent's route on the same host", got == (200, nonce.to_string()));
    // the page answers as soon as the port is bound; the line is written once the web boot
    // settled, a moment later: up to 10 s for it
    let mut log = read_lossy(&rig.log);
    for _ in 0..100 {
        if after_mark(&log).contains("fantastic: the canvas:") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        log = read_lossy(&rig.log);
    }
    // #1296: a headless start names the page its recorded host serves, once, on that host's port
    let said: Vec<&str> = after_mark(&log).lines().filter(|l| l.contains("fantastic: the canvas:")).collect();
    info.insert("announced".into(), json!(said));
    r.set("E138: b2 the headless start names the recorded host's page once", said.len() == 1 && said[0].contains(&format!(":{}/", rig.port)));
    Ok(())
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
