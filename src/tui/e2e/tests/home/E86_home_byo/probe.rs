//! E86 home_byo — the reskin contract's example client and its limits.
//!
//! 1. The example page: with `alpha` running and `beta` stopped, Chrome opens
//!    `http://127.0.0.1:<home port>/canvas_page/file/list.html`; it shows both
//!    rows with their statuses.
//! 2. Driving it: beta's Start reaches `running` within 30 s; its Stop reaches
//!    `stopped` within 20 s, and beta's registry entry has `pid: null` and
//!    `canvas: null`.
//! 3. A native client and the `Origin` rule:
//!    - `<home>/app/home.yaml` names the host's pid and the port the probe used;
//!    - a websocket to `/user/ws` with no `Origin` header gets an answer to `list`
//!      with both rows;
//!    - an upgrade with `Origin: http://example.invalid` gets 403;
//!    - a `user.forward` to `kernel` `update_agent` on `web` (adding an
//!      `allowed_origins`) is refused `unauthorized`.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/home/E86_home_byo`.

use fantastic_e2e::browser::home_live::{click, page_errors, q, state_of, yaml_of, HomeRig};
use fantastic_e2e::browser::home_native::{native_call, upgrade_status};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "home_byo", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FOREIGN: &str = "http://example.invalid";

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

fn row_of(state: &Value, path: &str) -> Value {
    state["rows"].as_array().into_iter().flatten().find(|x| x["path"] == path).cloned().unwrap_or_else(|| json!({}))
}

/// The JS that reads a row's status cell in the example page.
fn status(rid: &str) -> String {
    format!("{}?.dataset.status", q(&format!("#rows tr[data-id=\"{rid}\"] td.status")))
}

async fn drive(rig: &mut HomeRig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    rig.start_home().await?;
    let alpha = rig.fantastic("alpha", true).await?;
    let beta = rig.fantastic("beta", false).await?;
    let (ap, bp) = (state_of(&alpha), state_of(&beta));
    let state = rig
        .until_state("alpha running, beta stopped", |s| row_of(s, &ap)["status"] == "running" && row_of(s, &bp)["status"] == "stopped", 30.0)
        .await?;
    let id_of = |path: &str| -> Result<String> { Ok(row_of(&state, path)["id"].as_str().ok_or("a row has no id")?.to_string()) };
    let (aid, bid) = (id_of(&ap)?, id_of(&bp)?);
    let list_url = format!("http://127.0.0.1:{}/canvas_page/file/list.html", rig.home_port);
    let pg = rig.page(1400, 900, None).await?;
    let res: Result<()> = async {
        // 1. the example page
        pg.open(&list_url).await?;
        put(r, "both_rows", pg.until(&format!("{} === 'running' && {} === 'stopped'", status(&aid), status(&bid)), 20.0).await?);
        let text = pg.js("document.body.innerText").await?;
        info.insert("page_text".into(), json!(cut(text.as_str().unwrap_or(""), 600)));
        put(r, "protocol_checked", !truthy(&pg.js("document.getElementById('status').textContent.includes('not started')").await?));
        // 2. driving it
        put(r, "start_clicked", click(&pg, &format!("#rows tr[data-id=\"{bid}\"] button[data-intent=start]"), 10.0).await?);
        put(r, "running", pg.until(&format!("{} === 'running'", status(&bid)), 30.0).await?);
        put(r, "stop_clicked", click(&pg, &format!("#rows tr[data-id=\"{bid}\"] button[data-intent=stop]"), 10.0).await?);
        put(r, "stopped", pg.until(&format!("{} === 'stopped'", status(&bid)), 20.0).await?);
        let mut cleared = false;
        let mut reg = json!({});
        for _ in 0..100 {
            reg = rig.registry(&bid).unwrap_or_else(|| json!({}));
            if truthy(&reg) && reg["pid"].is_null() && reg["canvas"].is_null() {
                cleared = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        info.insert("registry_stopped".into(), reg);
        put(r, "registry_cleared", cleared);
        info.insert("clicks".into(), json!(pg.click_log.lock().expect("click log").clone()));
        let errs: Vec<String> = page_errors(&pg).into_iter().take(5).collect();
        info.insert("page_errors".into(), json!(errs));
        put(r, "no_page_errors", page_errors(&pg).is_empty());
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res?;
    // 3. a native client, and the Origin rule
    let run = yaml_of(&rig.home.join("app").join("home.yaml"))?;
    info.insert("run_file".into(), run.clone());
    put(r, "run_file_names_the_host", run["pid"].as_u64() == rig.home_pid().map(u64::from) && run["port"].as_u64() == Some(u64::from(rig.home_port)));
    let listed = native_call(rig.home_port, "home", json!({"type": "list"})).await?;
    info.insert(
        "native_list".into(),
        json!(listed["rows"].as_array().into_iter().flatten().map(|x| json!([x["name"], x["status"]])).collect::<Vec<_>>()),
    );
    let paths: Vec<&str> = listed["rows"].as_array().into_iter().flatten().filter_map(|x| x["path"].as_str()).collect();
    put(r, "native_admitted", listed["type"] == "state" && paths.contains(&ap.as_str()) && paths.contains(&bp.as_str()));
    let code = upgrade_status(rig.home_port, FOREIGN).await;
    info.insert("foreign_origin".into(), code.clone());
    put(r, "foreign_origin_403", code == json!(403));
    let widen = native_call(rig.home_port, "kernel", json!({"type": "update_agent", "id": "web", "allowed_origins": [FOREIGN]})).await?;
    info.insert("widen".into(), widen.clone());
    put(r, "cannot_widen", widen["reason"] == "unauthorized");
    put(r, "still_403", upgrade_status(rig.home_port, FOREIGN).await == json!(403));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = HomeRig::new(&ctx.dir)?;
    rig.build(&[]).await?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let res = drive(&mut rig, &mut r, &mut info).await;
    let stopped = rig.stop_all().await;
    res?;
    stopped?;
    let ok = !r.is_empty() && r.values().all(truthy);
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let note = if ok {
        "list.html lists and drives start/stop; no Origin admitted, a foreign one 403, the socket cannot widen it".to_string()
    } else {
        let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
        format!("failed: {} · {}", failed.join(", "), cut(&Value::Object(info).to_string(), 4000))
    };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_cell_is_read_by_its_row_id() {
        let js = status("g7");
        assert!(js.contains("tr[data-id=\\\"g7\\\"] td.status") && js.ends_with("?.dataset.status"), "{js}");
    }

    #[test]
    fn a_row_is_found_by_its_path() {
        let s = json!({"rows": [{"path": "/a", "id": "1"}]});
        assert_eq!(row_of(&s, "/a")["id"], "1");
        assert_eq!(row_of(&s, "/z"), json!({}));
    }
}
