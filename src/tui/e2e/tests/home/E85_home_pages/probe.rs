//! E85 home_pages — pages, the nav pill, the shortcuts, and a host restart.
//!
//! alpha and beta run; both are opened by row clicks, so the pill holds two pages
//! and beta is shown. Once both canvas frames have loaded, their `data-born` is
//! recorded and every child-frame navigation from then on is counted:
//!
//! - the pill to alpha, mod+2 to beta, mod+1 to alpha — after each, the home's own
//!   `list` names the shown page as its selection; mod+0 shows the Home;
//! - no child frame of the page navigated (a frame inside a canvas drawing its own cells is
//!   not one), and both frames are the ones born before;
//! - a second tab shows the same `aria-current` page (the state is the agent's),
//!   and a shortcut sent there moves the first tab too;
//! - mod+W with alpha shown closes alpha's page; alpha still runs (its lock is
//!   held, its canvas answers);
//! - the host restarts with beta selected: the reopened Home shows beta's page
//!   current and its frame loads its canvas again; alpha's page stays closed and
//!   alpha still runs.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/home/E85_home_pages`.

use fantastic_e2e::browser::home_live::{click, key, lock_pid, page_errors, q, state_of, HomePage, HomeRig, StateLog, StateTimeout, MOD};
use fantastic_e2e::browser::rig::http_get;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "home_pages", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CURRENT: &str = concat!(
    "(()=>{const b=document.querySelector('#home nav.nav-pill button[aria-current=page]');",
    " return b ? (b.classList.contains('nav-home') ? 'home' : b.dataset.id) : null;})()"
);

const BORN_JS: &str = concat!(
    "JSON.stringify(Object.fromEntries([...document.querySelectorAll('#home .page[data-id] iframe.canvas-frame')]",
    ".map(f=>[f.closest('.page').dataset.id, f.dataset.born])))"
);

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

fn row_of(state: &Value, path: &str) -> Value {
    state["rows"].as_array().into_iter().flatten().find(|x| x["path"] == path).cloned().unwrap_or_else(|| json!({}))
}

fn js(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

/// Every url in `urls` is a child frame in the page's frame tree.
async fn frames_loaded(pg: &HomePage, urls: &[String], timeout: f64) -> Result<bool> {
    for _ in 0..((timeout * 5.0) as u32) {
        let tree = pg.cdp("Page.getFrameTree", json!({})).await?;
        let kids: Vec<String> = tree["frameTree"]["childFrames"].as_array().into_iter().flatten().map(|c| c["frame"]["url"].as_str().unwrap_or("").to_string()).collect();
        if urls.iter().all(|u| kids.iter().any(|k| k.starts_with(u.as_str()))) {
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(false)
}

/// The home agent's selection is `want`, and this tab shows it current.
async fn selection_is(rig: &HomeRig, pg: &HomePage, want: Option<&str>, what: &str) -> Result<bool> {
    let shown = want.unwrap_or("home");
    let tab = pg.until(&format!("{CURRENT} === {}", js(shown)), 10.0).await?;
    let agent = match rig.until_state(what, |s| s["selection"] == want.map_or(Value::Null, |w| json!(w)), 10.0).await {
        Ok(_) => true,
        Err(e) if e.is::<StateTimeout>() => false,
        Err(e) => return Err(e),
    };
    Ok(tab && agent)
}

async fn born_of(pg: &HomePage) -> Result<Value> {
    Ok(serde_json::from_str(pg.js(BORN_JS).await?.as_str().unwrap_or("{}")).unwrap_or_else(|_| json!({})))
}

fn page_has(state: &Value, id: &str) -> bool {
    state["pages"].as_array().into_iter().flatten().any(|p| p == id)
}

async fn drive(rig: &mut HomeRig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    rig.start_home().await?;
    let alpha = rig.fantastic("alpha", true).await?;
    let beta = rig.fantastic("beta", true).await?;
    let (ap, bp) = (state_of(&alpha), state_of(&beta));
    let state = rig
        .until_state("alpha and beta running", |s| row_of(s, &ap)["status"] == "running" && row_of(s, &bp)["status"] == "running", 30.0)
        .await?;
    let field = |path: &str, key: &str, up: bool| -> Result<String> {
        let row = row_of(&state, path);
        let v = if up { &row["canvas"]["url"] } else { &row[key] };
        Ok(v.as_str().ok_or_else(|| format!("a row has no {key}"))?.to_string())
    };
    let (aid, bid) = (field(&ap, "id", false)?, field(&bp, "id", false)?);
    let urls = [(aid.clone(), field(&ap, "canvas.url", true)?), (bid.clone(), field(&bp, "canvas.url", true)?)];
    let pg = rig.page(1400, 900, None).await?;
    let res: Result<()> = async {
        // open alpha, back to the Home, open beta
        click(&pg, &format!("#home .home-row[data-id=\"{aid}\"] .name"), 10.0).await?;
        pg.until(&format!("{CURRENT} === {}", js(&aid)), 10.0).await?;
        click(&pg, "#home nav.nav-pill .nav-home", 10.0).await?;
        pg.until(&format!("{CURRENT} === 'home'"), 10.0).await?;
        click(&pg, &format!("#home .home-row[data-id=\"{bid}\"] .name"), 10.0).await?;
        put(
            r,
            "two_pages_beta_shown",
            pg.until(&format!("document.querySelectorAll('#home nav.nav-pill .nav-page').length === 2 && {CURRENT} === {}", js(&bid)), 10.0).await?,
        );
        put(r, "frames_loaded", frames_loaded(&pg, &[urls[0].1.clone(), urls[1].1.clone()], 20.0).await?);
        let born = born_of(&pg).await?;
        info.insert("born".into(), born.clone());
        let mut keys: Vec<&String> = born.as_object().map(|o| o.keys().collect()).unwrap_or_default();
        keys.sort();
        let mut want = vec![&aid, &bid];
        want.sort();
        put(r, "two_frames", keys == want);
        let tree = pg.cdp("Page.getFrameTree", json!({})).await?;
        pg.keep_navigations(tree["frameTree"]["frame"]["id"].as_str());
        // every state from here on: a frame dropped (not reloaded) would follow
        // a state where its row was not running at its url
        let log = StateLog::open(rig.home_port).await?;
        let (states, demotions) = (log.states.clone(), log.demotions.clone());

        // switch: the pill, then mod+2, then mod+1; mod+0 the Home
        click(&pg, &format!("#home nav.nav-pill .nav-page[data-id=\"{aid}\"]"), 10.0).await?;
        put(r, "pill_to_alpha", selection_is(rig, &pg, Some(&aid), "pill → alpha").await?);
        key(&pg, "2", MOD).await?;
        put(r, "mod2_to_beta", selection_is(rig, &pg, Some(&bid), "mod+2 → beta").await?);
        key(&pg, "1", MOD).await?;
        put(r, "mod1_to_alpha", selection_is(rig, &pg, Some(&aid), "mod+1 → alpha").await?);
        key(&pg, "0", MOD).await?;
        let home = selection_is(rig, &pg, None, "mod+0 → the Home").await?;
        put(r, "mod0_home", home && truthy(&pg.js(&format!("!!{}", q("#home .nav-home[aria-current=page]"))).await?));
        tokio::time::sleep(Duration::from_secs(1)).await; // a late reload would show by now
        pg.js("1").await?; // drain the events that arrived meanwhile
        info.insert("navigations".into(), json!(pg.navigations()));
        info.insert("nested_navigations".into(), json!(pg.nested_navigations()));
        put(r, "no_child_navigation", pg.navigations().is_empty());
        put(r, "frames_kept", born_of(&pg).await? == born);

        // a second tab shows the agent's selection, and moves it for both
        let pg2 = rig.page(1400, 900, None).await?;
        let tab2: Result<()> = async {
            put(r, "tab2_same_current", pg2.until(&format!("{CURRENT} === 'home'"), 10.0).await?);
            key(&pg2, "1", MOD).await?;
            let one = pg.until(&format!("{CURRENT} === {}", js(&aid)), 10.0).await?;
            let two = pg2.until(&format!("{CURRENT} === {}", js(&aid)), 10.0).await?;
            put(r, "tab2_moves_tab1", one && two);
            info.insert("page_errors_tab2".into(), json!(page_errors(&pg2).into_iter().take(5).collect::<Vec<_>>()));
            info.insert("keys_tab2".into(), json!(pg2.key_log.lock().expect("key log").clone()));
            Ok(())
        }
        .await;
        rig.close_page(pg2).await?;
        tab2?;
        let born_after = born_of(&pg).await?;
        log.close().await;
        let states: Vec<Value> = states.lock().expect("states").clone();
        let demotions: Vec<Value> = demotions.lock().expect("demotions").clone();
        info.insert("born_after_tab2".into(), born_after.clone());
        info.insert("navigations_after_tab2".into(), json!(pg.navigations()));
        info.insert("states_seen".into(), json!(states.len()));
        // every state in which an open page's row was not running at its first url
        let bad: Vec<Value> = states
            .iter()
            .filter(|st| [(&aid, &urls[0].1), (&bid, &urls[1].1)].iter().any(|(i, u)| st["rows"][i.as_str()] != json!(["running", u])))
            .take(10)
            .map(|st| json!({"seq": st["seq"], aid.as_str(): st["rows"][aid.as_str()], bid.as_str(): st["rows"][bid.as_str()]}))
            .collect();
        info.insert("page_rows_not_running".into(), json!(bad));
        let kept = born_after == born && pg.navigations().is_empty();
        put(r, "frames_still_kept", kept);
        info.insert("demotions".into(), json!(demotions));
        if !kept {
            // the probe behind each running row the home demoted, whole
            println!("demotions: {}", json!(demotions));
        }

        // mod+W closes the shown page (alpha); alpha keeps running
        key(&pg, "w", MOD).await?;
        let nav = q(&format!("#home .nav-page[data-id={}]", js(&aid)));
        let page = q(&format!("#home .page[data-id={}]", js(&aid)));
        put(r, "alpha_page_closed", pg.until(&format!("!{nav} && !{page}"), 10.0).await?);
        let state = rig.home_call(json!({"type": "list"})).await?;
        put(r, "alpha_not_a_page", !page_has(&state, &aid));
        put(r, "alpha_runs", lock_pid(&alpha).is_some() && http_get(&urls[0].1, 10.0).await.0 == 200);
        let errs: Vec<String> = page_errors(&pg).into_iter().take(5).collect();
        info.insert("page_errors".into(), json!(errs));
        put(r, "no_page_errors", errs.is_empty() && info["page_errors_tab2"] == json!([]));

        // the host restarts with beta selected: the pages and selection come back
        click(&pg, &format!("#home nav.nav-pill .nav-page[data-id=\"{bid}\"]"), 10.0).await?;
        put(r, "beta_selected", selection_is(rig, &pg, Some(&bid), "beta selected before the restart").await?);
        rig.restart_home().await?;
        pg.clear_logs();
        rig.open_home(&pg).await?;
        put(r, "listed_after_restart", pg.until("!!document.querySelector('#home .home-row')", 20.0).await?);
        put(
            r,
            "beta_current_after_restart",
            pg.until(&format!("!!{}", q(&format!("#home nav.nav-pill .nav-page[data-id={}][aria-current=page]", js(&bid)))), 20.0).await?,
        );
        let state = rig.home_call(json!({"type": "list"})).await?;
        info.insert("after_restart".into(), json!({"pages": state["pages"], "selection": state["selection"]}));
        let url = row_of(&state, &bp)["canvas"]["url"].as_str().map_or_else(|| urls[1].1.clone(), str::to_string);
        put(r, "beta_frame_after_restart", frames_loaded(&pg, &[url], 20.0).await?);
        let alpha_nav = truthy(&pg.js(&format!("!!{}", q(&format!("#home .nav-page[data-id={}]", js(&aid))))).await?);
        put(r, "alpha_page_stays_closed", !page_has(&state, &aid) && !alpha_nav);
        put(r, "alpha_still_runs", lock_pid(&alpha).is_some() && http_get(&urls[0].1, 10.0).await.0 == 200);
        let errs: Vec<String> = page_errors(&pg).into_iter().take(5).collect();
        put(r, "no_page_errors_after_restart", errs.is_empty());
        info.insert("page_errors_after_restart".into(), json!(errs));
        info.insert("keys_tab1".into(), json!(pg.key_log.lock().expect("key log").clone()));
        info.insert("clicks_tab1".into(), json!(pg.click_log.lock().expect("click log").clone()));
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
    if !ok {
        // the input's own evidence, whole: what held the focus, what the window
        // saw, what each missed click hit
        let ev: Map<String, Value> = info.iter().filter(|(k, _)| k.starts_with("keys") || k.starts_with("clicks")).map(|(k, v)| (k.clone(), v.clone())).collect();
        println!("input: {}", Value::Object(ev));
    }
    let note = if ok {
        "switched five times with no reload, two tabs one selection, mod+W closed a page, a restart kept the pages".to_string()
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
    fn the_pill_script_names_home_or_the_page_id() {
        assert!(CURRENT.contains("'home'") && CURRENT.contains("b.dataset.id") && CURRENT.contains("aria-current=page"));
    }

    #[test]
    fn born_is_read_per_page_as_one_json_string() {
        assert!(BORN_JS.starts_with("JSON.stringify(") && BORN_JS.contains("f.dataset.born"));
    }

    #[test]
    fn a_page_is_in_the_list_by_id() {
        let s = json!({"pages": ["a", "b"]});
        assert!(page_has(&s, "a") && !page_has(&s, "c"));
        assert_eq!(js("x\"y"), "\"x\\\"y\"");
    }
}
