//! E161 typed_peer_call — a call to a page agent on another kernel is typed by THAT
//! kernel's schema (#719, #728).
//!
//! The sender is `user.forward` (what a canvas tab's host call is), one of the senders that
//! type a call through `typing::payload`: for `<page guid>|view_root` it asks the page's
//! `docs {of: view_root, verb: place, part: schema}` first, then reads the text by it. The
//! evidence is what the page RECEIVED (its socket's frames, read over CDP), the layout record
//! on disk and the cell's frame on the page.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E161_typed_peer_call`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{b64_decode, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "typed_peer_call", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CELL: &str = "e161_typed";
const FAR: &str = "e161_far";
const BODY: &str = "<p id='e161'>typed by the page's schema</p>";
const RECT: [(&str, i64); 4] = [("x", 100), ("y", 200), ("width", 320), ("height", 180)];

/// A received frame's JSON: a text frame's whole, or a binary frame's head (CDP
/// gives it base64: `[4-byte big-endian head length | head | body]`); `None` when neither.
fn head_of(raw: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str(raw) {
        return Some(v);
    }
    let b = b64_decode(raw)?;
    let n = u32::from_be_bytes(b.get(..4)?.try_into().ok()?) as usize;
    serde_json::from_slice(b.get(4..(4 + n).min(b.len()))?).ok()
}

/// Every CALL frame the page received (`{type: call, target, payload}`), in order.
fn calls_received(frames: &[String]) -> Vec<Value> {
    frames.iter().filter_map(|raw| head_of(raw)).filter(|f| f["type"] == "call" && f["payload"].is_object()).collect()
}

fn is_docs_ask(f: &Value) -> bool {
    let p = &f["payload"];
    f["target"] == "kernel" && p["type"] == "docs" && p["of"] == "view_root" && p["verb"] == "place" && p["part"] == "schema"
}

fn is_place(f: &Value, cell: &str) -> bool {
    let p = &f["payload"];
    f["target"] == "view_root" && p["type"] == "place" && p["id"] == cell
}

fn number(v: &Value, want: i64) -> bool {
    v.is_number() && v.as_f64() == Some(want as f64)
}

fn seen(calls: &[Value]) -> Value {
    json!(calls.iter().map(|c| json!([c["target"], c["payload"]["type"]])).collect::<Vec<_>>())
}

/// Whether the free-canvas layout on disk holds `cell` at `want` within `secs`.
async fn until_rect(rig: &Rig, cell: &str, secs: f64) -> bool {
    for _ in 0..((secs * 5.0) as u64) {
        if let Some(got) = rig.rects("canvas").get(cell) {
            if got.as_object().is_some_and(|o| o.len() == RECT.len()) && RECT.iter().all(|(k, v)| number(&got[*k], *v)) {
                return true;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

async fn body(rig: &Rig, guid: &str, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    pg.keep_ws_received();
    // every geometry value written as TEXT, as a model's `<x>100</x>` is
    let mut text = Map::new();
    for (k, v) in RECT {
        text.insert(k.to_string(), json!(v.to_string()));
    }
    let mut place = json!({"type": "place", "kind": "html", "id": CELL, "bytes": BODY});
    place.as_object_mut().expect("object").extend(text.clone());
    let placed = host_call(rig.port, &format!("{guid}|view_root"), place).await?;
    info.insert("placed".into(), placed.clone());
    r.set("1 the place answers placed", placed["placed"] == CELL);
    pg.js("1").await?; // read the frame events Chrome sent up to now
    let calls = calls_received(&pg.ws_received());
    info.insert("calls_received".into(), seen(&calls));
    let asks: Vec<usize> = calls.iter().enumerate().filter(|(_, c)| is_docs_ask(c)).map(|(i, _)| i).collect();
    let places: Vec<usize> = calls.iter().enumerate().filter(|(_, c)| is_place(c, CELL)).map(|(i, _)| i).collect();
    r.set("2 the page was asked docs {of: view_root, verb: place, part: schema}", !asks.is_empty());
    r.set("3 the page received the place once, after the docs ask", places.len() == 1 && !asks.is_empty() && asks[0] < places[0]);
    let got = places.first().map_or(json!({}), |i| calls[*i]["payload"].clone());
    info.insert("place_received".into(), Value::Object(RECT.iter().map(|(k, _)| ((*k).to_string(), got[*k].clone())).collect()));
    r.set("4 the page received numbers (x == 100, y == 200, width, height)", truthy(&got) && RECT.iter().all(|(k, v)| number(&got[*k], *v)));
    r.set("5 the layout holds the cell at that rect", until_rect(rig, CELL, 15.0).await);
    info.insert("layout_rect".into(), rig.rects("canvas").get(CELL).cloned().unwrap_or(Value::Null));
    let style = format!(
        "(()=>{{const e=document.querySelector('.agent-frame[data-id={CELL}]');return e ? [e.style.left, e.style.top, e.style.width, e.style.height] : null;}})()"
    );
    let want: Vec<String> = ["x", "y", "width", "height"].iter().map(|k| format!("{}px", RECT.iter().find(|(n, _)| n == k).map_or(0, |(_, v)| *v))).collect();
    let lit = serde_json::to_string(&serde_json::to_string(&want)?)?;
    r.set("6 the cell's frame is drawn at that rect", pg.until(&format!("JSON.stringify({style}) === {lit}"), 15.0).await?);
    info.insert("frame_style".into(), pg.js(&style).await?);

    // ── negative: a value that is not a number is refused by its argument's name on
    //    the host; the place call never reaches the page
    pg.take_ws_received();
    let mut bad = json!({"type": "place", "kind": "html", "id": FAR, "bytes": BODY});
    bad.as_object_mut().expect("object").extend(text);
    bad["x"] = json!("far");
    let refused = host_call(rig.port, &format!("{guid}|view_root"), bad).await?;
    info.insert("refused".into(), refused.clone());
    r.set("7 x='far' is refused by argument name (bad_arg, arg x)", refused["reason"] == "bad_arg" && refused["arg"] == "x");
    tokio::time::sleep(Duration::from_secs(1)).await;
    pg.js("1").await?;
    let calls = calls_received(&pg.ws_received());
    info.insert("calls_received_after_refusal".into(), seen(&calls));
    r.set("8 the refused place never reached the page", !calls.iter().any(|c| is_place(c, FAR)));
    let drawn = pg.js(&format!("!!document.querySelector('.agent-frame[data-id={FAR}]')")).await?;
    r.set("9 no cell was made for it", !rig.rects("canvas").contains_key(FAR) && !truthy(&drawn));
    let errs = page_errors(&pg.logs());
    r.set("10 no page errors", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let guid = rig.page_guid();
    r.set("0 the page has a guid", !guid.is_empty());
    // the page's socket frames are read over CDP: Network is enabled before the page opens
    std::env::set_var("CANVAS_WS_LOG", "1");
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &guid, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_frame_and_a_binary_head_are_both_read() {
        let text = r#"{"type":"call","target":"view_root","payload":{"type":"place","id":"c"}}"#;
        assert_eq!(head_of(text).unwrap()["target"], "view_root");
        let head = br#"{"type":"call","payload":{}}"#;
        let mut raw = (head.len() as u32).to_be_bytes().to_vec();
        raw.extend_from_slice(head);
        raw.extend_from_slice(b"body");
        let b64 = fantastic_e2e::value::b64_encode(&raw);
        assert_eq!(head_of(&b64).unwrap()["type"], "call");
        assert!(head_of("%%%").is_none());
    }

    #[test]
    fn only_call_frames_with_a_payload_count() {
        let frames = vec![r#"{"type":"call","payload":{"type":"x"}}"#.to_string(), r#"{"type":"reply"}"#.to_string(), "junk".to_string()];
        assert_eq!(calls_received(&frames).len(), 1);
    }

    #[test]
    fn a_number_is_not_a_string_or_a_bool() {
        assert!(number(&json!(100), 100));
        assert!(number(&json!(100.0), 100));
        assert!(!number(&json!("100"), 100));
        assert!(!number(&json!(true), 1));
    }

    #[test]
    fn the_docs_ask_and_the_place_are_told_apart() {
        let ask = json!({"target": "kernel", "payload": {"type": "docs", "of": "view_root", "verb": "place", "part": "schema"}});
        assert!(is_docs_ask(&ask) && !is_place(&ask, CELL));
        let place = json!({"target": "view_root", "payload": {"type": "place", "id": CELL}});
        assert!(is_place(&place, CELL) && !is_docs_ask(&place));
    }
}
