//! E41 deck_order — read a many-panel deck (UA + EN twins), find its order and the gap. — Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E41_deck_order`.

use fantastic_e2e::browser::rig::{ask, html_cell_default, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool, has_num};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "deck_order", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The 14 slots after Python's `random.seed(41); random.shuffle(spots)` over
/// `[(700 + 330 * (i % 4), 60 + 260 * (i // 4)) for i in range(14)]`, precomputed.
const SPOTS: [(i64, i64); 14] = [
    (1030, 60),
    (1360, 580),
    (1030, 580),
    (700, 60),
    (1690, 320),
    (700, 840),
    (1690, 580),
    (700, 580),
    (700, 320),
    (1030, 840),
    (1360, 60),
    (1690, 60),
    (1030, 320),
    (1360, 320),
];

/// A received `call` frame's target (its id, without a page guid) and payload.
fn call_payload(frame: &str) -> Option<(String, Value)> {
    let m: Value = serde_json::from_str(frame).ok()?; // a binary frame (base64) or not JSON
    if m["type"] != "call" || !m["payload"].is_object() {
        return None;
    }
    let target = match &m["target"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    Some((target.rsplit('|').next().unwrap_or("").to_string(), m["payload"].clone()))
}

async fn drive(rig: &mut Rig) -> Result<(bool, String, Vec<String>)> {
    let rp = rig.page(1800, 1000, &[]).await?;
    rp.keep_ws_received();
    let total = rig.budget(rig.limits["total_seconds"].as_f64().unwrap_or(0.0), 0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (done, said) = ask(rig, &rp, 250, 300, "What is this deck? In what order do the slides go, and is anything missing?", total, quiet).await?;
    rp.js("1").await?; // read the frames still queued
    let frames = rp.ws_received();
    rig.close_page(rp).await?;
    Ok((done, said, frames))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    let ua = [(1, "Титр і Земля"), (2, "Болванка"), (3, "Коілган"), (4, "Постріл"), (6, "Енергія"), (7, "Удар"), (8, "Підсумок")];
    let en = [(1, "Title and Earth"), (2, "Penetrator"), (3, "Coilgun"), (4, "Fire"), (6, "Energy"), (7, "Impact"), (8, "Summary")];
    let mut cells = Vec::new();
    for (i, (n, t)) in ua.iter().enumerate() {
        let (x, y) = SPOTS[i];
        cells.push(html_cell_default(&format!("ua_{n}"), &format!("{n}. {t}"), x, y, &format!("<h1>{n}. {t}</h1><p>слайд {n}</p>")));
    }
    for (i, (n, t)) in en.iter().enumerate() {
        let (x, y) = SPOTS[7 + i];
        cells.push(html_cell_default(&format!("en_{n}"), &format!("EN:{n}. {t}"), x, y, &format!("<h1>{n}. {t}</h1><p>slide {n}</p>")));
    }
    rig.init(&cells, &[], false).await?;

    // the host's log names a page call's verb, not its payload: the page's received
    // frames (CDP, Network enabled before the page opens) carry each call whole
    std::env::set_var("CANVAS_WS_LOG", "1");

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (_done, said, frames) = res?;
    let looks = rig.looks_since_spawn();
    // a `reflect` of the root view with the whole tree (`tree` absent or `all`, nothing
    // cut) lists every cell at once
    let roots: Vec<Value> =
        frames.iter().filter_map(|f| call_payload(f)).filter(|(t, p)| t == "view_root" && p["type"] == "reflect").map(|(_, p)| p).collect();
    let whole_root = roots.iter().any(|p| {
        p.get("tree").is_none_or(|t| t == "all") && !fantastic_e2e::value::truthy(&p["show_subtrees"]) && !fantastic_e2e::value::truthy(&p["ignore_subtrees"])
    });
    let whole = whole_root || looks.iter().any(|x| x.starts_with("web_loader call load_tree")); // every record at once
    let looked: std::collections::BTreeSet<&str> =
        looks.iter().filter(|c| c.ends_with(" call reflect") || c.ends_with(" call get_html")).map(|c| c.split(' ').next().unwrap_or("")).collect();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("looks".into(), json!(looks));
    rig.summary.insert("view_root_reflects".into(), json!(roots));
    println!("looks: {:?} · answer: {}", &looks[..looks.len().min(20)], said.chars().take(500).collect::<String>());
    let gap = has_num(&said, "5");
    let langs = Regex::new(r"(?i)english|\ben\b")?.is_match(&said) && Regex::new(r"(?i)ukrain|україн|\bua\b")?.is_match(&said);
    let ok = (looked.len() >= 8 || whole) && gap && langs;
    let tree = if whole { format!(" + the whole tree ({})", if whole_root { "view_root reflect tree=all" } else { "load_tree" }) } else { String::new() };
    Ok(rig.finish(ok, &format!("looked: {} cells{tree} · names the missing 5: {} · both languages: {}", looked.len(), py_bool(gap), py_bool(langs))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_frame_names_its_target_without_the_guid() {
        let (t, p) = call_payload(r#"{"type":"call","target":"g1|view_root","payload":{"type":"reflect"}}"#).unwrap();
        assert_eq!((t.as_str(), p["type"].as_str()), ("view_root", Some("reflect")));
        assert!(call_payload("not json").is_none());
        assert!(call_payload(r#"{"type":"reply","payload":{}}"#).is_none());
        assert!(call_payload(r#"{"type":"call","payload":"x"}"#).is_none());
    }

    #[test]
    fn a_number_is_whole() {
        assert!(has_num("slide 5 is missing", "5"));
        assert!(!has_num("slides 15 and 52", "5"));
        assert!(has_num("5", "5"));
    }

    #[test]
    fn the_shuffle_is_the_seeded_one() {
        assert_eq!(SPOTS.len(), 14);
        let mut s: Vec<_> = SPOTS.to_vec();
        s.sort();
        let mut all: Vec<(i64, i64)> = (0..14).map(|i| (700 + 330 * (i % 4), 60 + 260 * (i / 4))).collect();
        all.sort();
        assert_eq!(s, all);
    }
}
