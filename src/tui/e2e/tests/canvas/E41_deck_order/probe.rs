//! E41 deck_order — read a many-panel deck (UA + EN twins), find its order and the gap.
//!
//! Why whole product: a real model reads a deck of fourteen slide views and orders them, and the host's call log is the evidence.

use fantastic_e2e::browser::rig::{ask_seeded, Rig};
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool, has_num};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "deck_order", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The 14 slots after a seeded shuffle (seed 41) of the grid
/// `x = 700 + 330 * (i % 4)`, `y = 60 + 260 * (i / 4)` for `i` in `0..14`, precomputed.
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

/// The slides' folder in the project: the work folder's bridge (`files`) lets the views read only it.
const DECK: &str = "deck/";

/// A slide: a FILE VIEW agent (`file_bridge view: file`) on `deck/<id>.txt`, placed on the canvas.
fn slide(id: &str, name: &str, x: i64, y: i64) -> Value {
    json!({"id": id, "handler_module": "file_bridge.tools", "display_name": name, "view": "file", "bridge": "files",
           "path": format!("{DECK}{id}.txt"), "can": {"files": {"call": ["read", "watch_path", "unwatch_path"]}},
           "x": x, "y": y, "w": 340, "h": 240})
}

/// `<target> call <verb>` of every call the host logged to one of `ids` (the AI looking at a slide).
fn looks_at(log: &str, ids: &[String]) -> Vec<String> {
    let re = Regex::new(r"^\[\d+\] (\S+) call (\S+)").expect("a valid pattern");
    log.lines()
        .filter_map(|l| re.captures(l))
        .filter(|m| ids.iter().any(|i| *i == m[1]) || (&m[1] == "canvas_root" && &m[2] == "reflect"))
        .map(|m| format!("{} call {}", &m[1], &m[2]))
        .collect()
}

async fn drive(rig: &mut Rig) -> Result<(bool, String)> {
    let rp = rig.page(1800, 1000, &[]).await?;
    rp.keep_ws_received();
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (done, said) = ask_seeded(&rp, "What is this deck? In what order do the slides go, and is anything missing?", total, quiet).await?;
    rig.close_page(rp).await?;
    Ok((done, said))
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
    std::fs::create_dir_all(rig.proj.join(DECK))?;
    let mut cells = Vec::new();
    for (i, (n, t)) in ua.iter().enumerate() {
        let (x, y) = SPOTS[i];
        let id = format!("ua_{n}");
        std::fs::write(rig.proj.join(DECK).join(format!("{id}.txt")), format!("{n}. {t}\nслайд {n}\n"))?;
        cells.push(slide(&id, &format!("{n}. {t}"), x, y));
    }
    for (i, (n, t)) in en.iter().enumerate() {
        let (x, y) = SPOTS[7 + i];
        let id = format!("en_{n}");
        std::fs::write(rig.proj.join(DECK).join(format!("{id}.txt")), format!("{n}. {t}\nslide {n}\n"))?;
        cells.push(slide(&id, &format!("EN:{n}. {t}"), x, y));
    }
    let ids: Vec<String> = cells.iter().filter_map(|c| c["id"].as_str().map(str::to_string)).collect();
    rig.init_with_chat((250, 300), &json!({}), &cells, &[]).await?;
    // the work folder's bridge is deny-all: the views read the deck only
    rig.stop().await;
    rig.patch_host_agent("files", &json!({"allow": [DECK]}))?;
    rig.start().await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (_done, said) = res?;
    // the host's log names every call to an agent: the AI's reads of the slides, and a
    // `reflect` of the canvas (its children, every slide at once)
    let looks = looks_at(&read_lossy(&rig.log), &ids);
    let whole = looks.iter().any(|x| x == "canvas_root call reflect");
    let looked: std::collections::BTreeSet<&str> =
        looks.iter().filter(|c| c.ends_with(" call reflect") || c.ends_with(" call read")).map(|c| c.split(' ').next().unwrap_or("")).filter(|c| *c != "canvas_root").collect();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("looks".into(), json!(looks));
    println!("looks: {:?} · answer: {}", &looks[..looks.len().min(20)], said.chars().take(500).collect::<String>());
    let gap = has_num(&said, "5");
    let langs = Regex::new(r"(?i)english|\ben\b")?.is_match(&said) && Regex::new(r"(?i)ukrain|україн|\bua\b")?.is_match(&said);
    let ok = (looked.len() >= 8 || whole) && gap && langs;
    let tree = if whole { " + the whole tree (canvas_root reflect)".to_string() } else { String::new() };
    Ok(rig.finish(ok, &format!("looked: {} cells{tree} · names the missing 5: {} · both languages: {}", looked.len(), py_bool(gap), py_bool(langs))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_is_a_call_to_a_slide_or_a_reflect_of_the_canvas() {
        let log = "[1] ua_1 call read · {}\n[2] files call read\n[3] canvas_root call reflect\n[4] canvas_root call state\nnoise\n[5] en_8 call reflect";
        let ids = vec!["ua_1".to_string(), "en_8".to_string()];
        assert_eq!(looks_at(log, &ids), vec!["ua_1 call read", "canvas_root call reflect", "en_8 call reflect"]);
    }

    #[test]
    fn a_slide_is_a_file_view_on_the_deck() {
        let s = slide("ua_1", "1. A", 700, 60);
        assert_eq!((s["view"].as_str(), s["bridge"].as_str(), s["path"].as_str()), (Some("file"), Some("files"), Some("deck/ua_1.txt")));
        assert_eq!(s["can"]["files"]["call"][0], "read");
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
