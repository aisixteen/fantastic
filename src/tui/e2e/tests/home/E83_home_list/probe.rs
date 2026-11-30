//! E83 home_list — the Home page lists the home's fantastics.
//!
//! The fixture: `alpha` running, `beta` registered and then stopped cleanly, and
//! `gamma` registered and stopped, then its folder renamed away: its record is
//! unreadable and nobody picked it, so its row has no name (a row is named only from
//! its recorded work folder or the picked one). The Home shows three `.home-row`s
//! in registry order — each its name, its state folder, its status
//! (running / stopped / missing, labelled), beta's last seen — with the buttons its
//! actions offer (open is the row's own click). A plain tab (no native shell) has a
//! path field, and the page stored its root `home_page` through `web_loader`.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/home/E83_home_list`.

use fantastic_e2e::browser::home_live::{page_errors, q, state_of, HomeRig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "home_list", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ROWS: &str = concat!(
    "[...document.querySelectorAll('#home .home-row')].map(r=>({id:r.dataset.id,",
    " name:r.querySelector('.name')?.textContent, path:r.querySelector('.path')?.textContent, title:r.querySelector('.path')?.title,",
    " status:r.querySelector('.status')?.dataset.status, label:r.querySelector('.status')?.textContent,",
    " seen:r.querySelector('.last-seen')?.textContent ?? '', buttons:[...r.querySelectorAll('button[data-intent]')].map(b=>b.dataset.intent)}))"
);

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

/// The row by name (the last of a name wins, as a dict does).
fn by_name(rows: &[Value]) -> BTreeMap<String, &Value> {
    rows.iter().map(|x| (x["name"].as_str().unwrap_or("").to_string(), x)).collect()
}

fn field<'a>(by: &'a BTreeMap<String, &Value>, name: &str, key: &str) -> &'a Value {
    by.get(name).map_or(&Value::Null, |r| &r[key])
}

async fn drive(rig: &mut HomeRig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    rig.start_home().await?;
    let alpha = rig.fantastic("alpha", true).await?;
    let beta = rig.fantastic("beta", false).await?;
    let gamma = rig.fantastic("gamma", false).await?;
    std::fs::rename(&gamma, rig.art.join("gamma-gone"))?;
    let want: BTreeMap<String, String> = [(state_of(&alpha), "running"), (state_of(&beta), "stopped"), (state_of(&gamma), "missing")]
        .into_iter()
        .map(|(k, v)| (k, v.to_string()))
        .collect();
    let state = rig
        .until_state(
            "alpha running, beta stopped, gamma missing",
            |s| {
                let got: BTreeMap<String, String> = s["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|x| (x["path"].as_str().unwrap_or("").to_string(), x["status"].as_str().unwrap_or("").to_string()))
                    .collect();
                got == want
            },
            30.0,
        )
        .await?;
    info.insert(
        "state_rows".into(),
        json!(state["rows"].as_array().into_iter().flatten().map(|x| json!([x["name"], x["status"], x["actions"]])).collect::<Vec<_>>()),
    );
    let pg = rig.page(1400, 900, None).await?;
    let res: Result<()> = async {
        put(
            r,
            "three_rows",
            pg.until(
                "document.querySelectorAll('#home .home-row').length === 3 && [...document.querySelectorAll('#home .home-row .status')].map(s=>s.dataset.status).sort().join() === 'missing,running,stopped'",
                20.0,
            )
            .await?,
        );
        let rows_v = pg.js(ROWS).await?;
        let rows: Vec<Value> = rows_v.as_array().cloned().unwrap_or_default();
        info.insert("rows".into(), json!(rows));
        let ids: Vec<Value> = rows.iter().map(|x| x["id"].clone()).collect();
        put(r, "registry_order", ids == rig.registry_order().into_iter().map(Value::String).collect::<Vec<_>>());
        let by = by_name(&rows);
        put(r, "names", by.keys().map(String::as_str).collect::<Vec<_>>() == ["", "alpha", "beta"]);
        // gamma: no readable record, no picked folder: no name
        let paths = [("alpha", state_of(&alpha)), ("beta", state_of(&beta)), ("", state_of(&gamma))];
        put(r, "paths", paths.iter().all(|(n, p)| field(&by, n, "path") == &json!(p) && field(&by, n, "title") == &json!(p)));
        let col = |key: &str| -> Vec<Value> { ["alpha", "beta", ""].iter().map(|n| field(&by, n, key).clone()).collect() };
        put(r, "statuses", col("status") == [json!("running"), json!("stopped"), json!("missing")]);
        put(r, "labels", col("label") == [json!("Running"), json!("Stopped"), json!("Folder not found")]);
        put(r, "beta_last_seen", field(&by, "beta", "seen").as_str().unwrap_or("").starts_with("last seen "));
        let buttons: Vec<Vec<String>> = col("buttons")
            .iter()
            .map(|b| {
                let mut v: Vec<String> = b.as_array().into_iter().flatten().map(|x| x.as_str().unwrap_or("").to_string()).collect();
                v.sort();
                v
            })
            .collect();
        put(r, "buttons", buttons == [vec!["remove", "stop"], vec!["remove", "start"], vec!["remove"]]);
        put(
            r,
            "path_field",
            truthy(&pg.js(&format!("!!{} && !{}", q("#home form.open-path input[name=path]"), q("#home button.open-folder"))).await?),
        );
        put(r, "title", pg.js("document.title").await? == json!("Aisixteen Fantastic · home"));
        // no problem, no page shown: no toast, no notice and no status capsule on screen
        put(
            r,
            "nothing_floats",
            truthy(&pg.js("['.problem','.notice','.status-capsule'].every(s=>getComputedStyle(document.querySelector('#home '+s)).display==='none')").await?),
        );
        put(r, "home_current", truthy(&pg.js(&format!("!!{}", q("#home nav.nav-pill .nav-home[aria-current=page]"))).await?));
        // the page stored its root through `web_loader` (`<home>/app/web/`)
        let record = rig.home.join("app").join("web").join("agents").join("home_page").join("agent.yaml");
        for n in 0..100 {
            if record.is_file() {
                info.insert("root_record_after_s".into(), json!(f64::from(n) / 10.0));
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        put(r, "root_record", record.is_file());
        if record.is_file() {
            info.insert("root_record".into(), json!(cut(&fantastic_e2e::oslayer::read_lossy(&record), 300)));
        }
        let errs: Vec<String> = page_errors(&pg).into_iter().take(5).collect();
        put(r, "no_page_errors", errs.is_empty());
        info.insert("page_errors".into(), json!(errs));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res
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
        "three rows, in registry order, with their statuses and buttons".to_string()
    } else {
        let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
        format!("failed: {} · {}", failed.join(", "), cut(&Value::Object(info).to_string(), 1500))
    };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_found_by_its_name_and_a_nameless_one_by_the_empty_string() {
        let rows = vec![json!({"name": "alpha", "status": "running"}), json!({"name": "", "status": "missing"})];
        let by = by_name(&rows);
        assert_eq!(field(&by, "", "status"), "missing");
        assert_eq!(field(&by, "nobody", "status"), &Value::Null);
    }

    #[test]
    fn the_rows_script_reads_every_field_the_checks_use() {
        for k in ["dataset.id", ".name", ".path", ".status", ".last-seen", "button[data-intent]"] {
            assert!(ROWS.contains(k), "{k}");
        }
    }
}
