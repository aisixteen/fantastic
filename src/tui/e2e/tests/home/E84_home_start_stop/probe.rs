//! E84 home_start_stop — start, open, stop and Open Folder from the Home.
//!
//! 1. beta is registered and stopped: its row's Start reaches `running` within
//!    30 s, and the registry names its pid and canvas;
//! 2. a click on its row opens its page: the page's `iframe.canvas-frame` shows the
//!    row's canvas url, and that frame loads (it is in `Page.getFrameTree`);
//! 3. the page's Stop: its state card shows `stopping`, then `stopped`, within 20 s,
//!    and the registry's pid and canvas are null;
//! 4. a second tab under a native shell's flag (`__FANTASTIC_SHELL__`, defined
//!    before load) has Open Folder: it goes through the flag's `pickFolder`, and the
//!    folder it names is added and reaches `running` within 30 s.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/home/E84_home_start_stop`.

use fantastic_e2e::browser::home_live::{click, key, os_shell, page_errors, q, state_of, HomeRig, StateTimeout};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "home_start_stop", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

// every status a page's state card shows, as it changes (the stopping beat can be short)
const WATCH_CARD: &str = concat!(
    "(()=>{window.__cards=[]; const seen=()=>{const c=document.querySelector('#home .page[data-id=\"%s\"] .state-card');\n",
    "  const s=c?c.dataset.status:'none'; if(window.__cards[window.__cards.length-1]!==s) window.__cards.push(s);};\n",
    "  new MutationObserver(seen).observe(document.getElementById('home'),{subtree:true,childList:true,attributes:true}); seen(); return true;})()"
);

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

fn row_of(state: &Value, path: &str) -> Value {
    state["rows"].as_array().into_iter().flatten().find(|x| x["path"] == path).cloned().unwrap_or_else(|| json!({}))
}

/// The registry's pid and canvas are both null (polled, 0.2 s apart, up to 100 times).
async fn cleared(rig: &HomeRig, bid: &str, info: &mut Map<String, Value>) -> bool {
    let mut reg = json!({});
    let mut ok = false;
    for _ in 0..100 {
        reg = rig.registry(bid).unwrap_or_else(|| json!({}));
        if truthy(&reg) && reg["pid"].is_null() && reg["canvas"].is_null() {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    info.insert("registry_stopped".into(), reg);
    ok
}

async fn drive(rig: &mut HomeRig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    rig.start_home().await?;
    let beta = rig.fantastic("beta", false).await?;
    let bp = state_of(&beta);
    let state = rig.until_state("beta stopped", |s| row_of(s, &bp)["status"] == "stopped", 30.0).await?;
    let bid = row_of(&state, &bp)["id"].as_str().ok_or("beta's row has no id")?.to_string();
    let row = format!("#home .home-row[data-id=\"{bid}\"]");
    let pg = rig.page(1400, 900, None).await?;
    let res: Result<()> = async {
        // 1. start
        put(r, "start_clicked", click(&pg, &format!("{row} button[data-intent=start]"), 10.0).await?);
        put(r, "running", pg.until(&format!("{}?.dataset.status === 'running'", q(&format!("{row} .status"))), 30.0).await?);
        let reg = rig.registry(&bid).unwrap_or_else(|| json!({}));
        info.insert("registry_running".into(), reg.clone());
        put(r, "registry_pid_canvas", reg["pid"].is_i64() && truthy(&reg["canvas"]));
        // 2. open its page
        put(r, "row_clicked", click(&pg, &format!("{row} .name"), 10.0).await?);
        let state = rig.until_state("beta's page shown", |s| s["selection"] == bid.as_str(), 10.0).await?;
        let url = row_of(&state, &bp)["canvas"]["url"].as_str().map(str::to_string);
        let frame = format!("#home .page[data-id=\"{bid}\"] iframe.canvas-frame");
        put(r, "frame_src", pg.until(&format!("{}?.src === {}", q(&frame), serde_json::to_string(&url)?), 10.0).await?);
        let (mut loaded, mut kids): (bool, Vec<String>) = (false, Vec::new());
        for _ in 0..100 {
            let tree = pg.cdp("Page.getFrameTree", json!({})).await?;
            kids = tree["frameTree"]["childFrames"].as_array().into_iter().flatten().map(|c| c["frame"]["url"].as_str().unwrap_or("").to_string()).collect();
            let want = url.clone().unwrap_or_else(|| "\0".to_string());
            if kids.iter().any(|u| u.starts_with(&want)) {
                loaded = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        info.insert("child_frames".into(), json!(kids));
        put(r, "frame_loaded", loaded);
        // 3. stop from the page
        pg.js(&WATCH_CARD.replace("%s", &bid)).await?;
        put(r, "stop_clicked", click(&pg, &format!("#home .page[data-id=\"{bid}\"] .controls button[data-intent=stop]"), 10.0).await?);
        let card = q(&format!("#home .page[data-id=\"{bid}\"] .state-card"));
        put(r, "stopped", pg.until(&format!("{card}?.dataset.status === 'stopped'"), 20.0).await?);
        let cards_v = pg.js("window.__cards").await?;
        let cards: Vec<String> = cards_v.as_array().into_iter().flatten().map(|c| c.as_str().unwrap_or("").to_string()).collect();
        info.insert("cards".into(), json!(cards));
        put(
            r,
            "stopping_then_stopped",
            cards.iter().any(|c| c == "stopping")
                && cards.last().is_some_and(|c| c == "stopped")
                && cards.iter().position(|c| c == "stopping").is_some_and(|i| i < cards.len() - 1),
        );
        let c = cleared(rig, &bid, info).await;
        put(r, "registry_cleared", c);
        info.insert("clicks_tab1".into(), json!(pg.click_log.lock().expect("click log").clone()));
        put(r, "no_page_errors", page_errors(&pg).is_empty());
        info.insert("page_errors".into(), json!(page_errors(&pg).into_iter().take(5).collect::<Vec<_>>()));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res?;
    // 4. Open Folder through a native shell's pickFolder
    let delta = rig.art.join("delta");
    std::fs::create_dir(&delta)?;
    rig.folders.push(("delta".into(), delta.clone()));
    let (os_name, webview) = os_shell();
    let flag = format!(
        "window.__FANTASTIC_SHELL__ = Object.freeze({{name: 'probe', os: {}, webview: {}, backdrop: 'web', pickFolder: async () => [{}]}});",
        json!(os_name),
        json!(webview),
        json!(delta.to_string_lossy())
    );
    info.insert("selection_before_tab".into(), rig.home_call(json!({"type": "list"})).await?["selection"].clone());
    let pg = rig.page(1400, 900, Some(&flag)).await?;
    let res: Result<()> = async {
        // beta's page is still the selection (steps 2–3), so this tab opens
        // slid to it: show the Home first, where Open Folder is
        pg.until(&format!("!!{}", q("#home button.open-folder")), 10.0).await?;
        let before = pg.rect("#home button.open-folder").await?;
        info.insert("open_folder_rect_before".into(), before.map_or(Value::Null, |b| json!({"x": b.x, "y": b.y, "w": b.w, "h": b.h})));
        // a fresh tab OPENS on the selected page (no slide from the Home)
        put(r, "opens_on_selection", before.is_some_and(|b| b.x + b.w <= 0.0));
        key(&pg, "0", fantastic_e2e::browser::home_live::MOD).await?;
        put(r, "home_shown", pg.until(&format!("!!{}", q("#home nav.nav-pill .nav-home[aria-current=page]")), 10.0).await?);
        put(r, "open_folder_shown", pg.until(&format!("!!{} && !{}", q("#home button.open-folder"), q("#home form.open-path")), 10.0).await?);
        put(r, "open_hint", truthy(&pg.js("document.body.innerText.includes('or drop a folder anywhere')").await?));
        let after = pg.rect("#home button.open-folder").await?;
        info.insert("open_folder_rect".into(), after.map_or(Value::Null, |b| json!({"x": b.x, "y": b.y, "w": b.w, "h": b.h})));
        put(r, "open_folder_clicked", click(&pg, "#home button.open-folder", 10.0).await?);
        info.insert("keys_tab2".into(), json!(pg.key_log.lock().expect("key log").clone()));
        info.insert("clicks_tab2".into(), json!(pg.click_log.lock().expect("click log").clone()));
        let dp = state_of(&delta);
        let st = match rig.until_state("delta running", |s| row_of(s, &dp)["status"] == "running", 30.0).await {
            Ok(s) => s,
            Err(e) if e.is::<StateTimeout>() => {
                // what the page said (a refused open shows as its notice)
                info.insert("notice".into(), pg.js(&format!("{}?.textContent ?? ''", q("#home .notice"))).await?);
                info.insert("delta_wait".into(), json!(cut(&e.to_string(), 600)));
                put(r, "delta_running", false);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        put(r, "delta_running", true);
        let did = row_of(&st, &dp)["id"].as_str().ok_or("delta's row has no id")?.to_string();
        let status = q(&format!("#home .home-row[data-id=\"{did}\"] .status"));
        put(r, "delta_row_running", pg.until(&format!("{status}?.dataset.status === 'running'"), 10.0).await?);
        put(r, "no_page_errors_shell", page_errors(&pg).is_empty());
        info.insert("page_errors_shell".into(), json!(page_errors(&pg).into_iter().take(5).collect::<Vec<_>>()));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res
}

fn clicks_of(rig: &HomeRig) -> Value {
    json!(rig.click_logs.iter().map(|l| l.lock().expect("click log").clone()).collect::<Vec<_>>())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = HomeRig::new(&ctx.dir)?;
    rig.build(&[]).await?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let res = drive(&mut rig, &mut r, &mut info).await;
    if res.is_err() {
        // a missed click ends a wait before the input evidence below is reached:
        // print the samples of every missed click first
        println!("input: {}", json!({"clicks": clicks_of(&rig)}));
    }
    let stopped = rig.stop_all().await;
    res?;
    stopped?;
    let ok = !r.is_empty() && r.values().all(truthy);
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    if !ok {
        // the input's own evidence, whole: what held the focus, what the window
        // saw, what each missed click hit
        let ev: Map<String, Value> = info.iter().filter(|(k, _)| k.starts_with("keys") || k.starts_with("clicks")).map(|(k, v)| (k.clone(), v.clone())).collect();
        println!("input: {}", Value::Object(ev));
    }
    let note = if ok {
        let cards: Vec<&str> = info["cards"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        format!("start → running, a live frame, stop → {}, Open Folder through pickFolder", cards.join(" → "))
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
    fn the_card_watch_names_its_page_and_keeps_every_change() {
        let js = WATCH_CARD.replace("%s", "g1");
        assert!(js.contains("[data-id=\"g1\"] .state-card") && !js.contains("%s"));
        assert!(js.contains("window.__cards.push(s)"));
    }

    #[test]
    fn a_row_is_found_by_its_path() {
        let s = json!({"rows": [{"path": "/a", "id": "1"}, {"path": "/b", "id": "2"}]});
        assert_eq!(row_of(&s, "/b")["id"], "2");
        assert_eq!(row_of(&s, "/c"), json!({}));
    }
}
