//! THE CAPTURE SELF-TEST (#927): the checks pass a good manifest and picture, and fail a broken
//! one (a missing part, an overlap, a part outside the viewport or of no size, a blank picture),
//! each failure naming its state. No browser: manifests are built here and the pictures are
//! checked-in PNG fixtures.

use super::manifest::{Manifest, Part};
use super::report::{self, Record};
use super::*;

const BLANK: &[u8] = include_bytes!("fixtures/blank.png");
const DRAWN: &[u8] = include_bytes!("fixtures/drawn.png");
const STORED: &[u8] = include_bytes!("fixtures/stored.png");
const FIXED: &[u8] = include_bytes!("fixtures/fixed.png");

fn part(agent: Option<&str>, name: Option<&str>, rect: [f64; 4]) -> Part {
    Part {
        agent: agent.map(str::to_string),
        part: name.map(str::to_string),
        rect,
    }
}

/// A good wide-fit state with two chats: the list, two frames side by side.
fn good() -> Manifest {
    Manifest {
        state: "wide-col-dark-many".into(),
        viewport: [1400.0, 900.0],
        parts: vec![
            part(None, Some("agents-list"), [0.0, 0.0, 240.0, 900.0]),
            part(Some("a"), None, [260.0, 20.0, 500.0, 400.0]),
            part(Some("a"), Some("frame-head"), [260.0, 20.0, 500.0, 28.0]),
            part(Some("a"), Some("frame-body"), [260.0, 48.0, 500.0, 372.0]),
            part(Some("b"), Some("frame-head"), [260.0, 440.0, 500.0, 28.0]),
            part(Some("b"), Some("frame-body"), [260.0, 468.0, 500.0, 372.0]),
        ],
    }
}

fn state(run: &'static str, mode: &'static str, agents: Agents, extra: Extra) -> State {
    State {
        run,
        mode,
        skin: "dark",
        agents,
        extra,
    }
}

#[test]
fn a_good_manifest_passes_its_spec() {
    let s = state("wide", "fit", Agents::Many, Extra::None);
    assert_eq!(spec::check(&good(), &spec_for(&s)), Vec::<String>::new());
}

#[test]
fn a_missing_part_fails_by_state_and_part() {
    let mut m = good();
    m.parts.retain(|p| p.part.as_deref() != Some("agents-list"));
    let s = state("wide", "fit", Agents::Many, Extra::None);
    assert_eq!(
        spec::check(&m, &spec_for(&s)),
        ["wide-col-dark-many: no agents-list drawn"]
    );
}

#[test]
fn frames_of_two_agents_that_overlap_fail_and_spatial_lets_them() {
    let mut m = good();
    m.parts[5].rect = [300.0, 100.0, 500.0, 372.0];
    let col = state("wide", "fit", Agents::Many, Extra::None);
    assert_eq!(
        spec::check(&m, &spec_for(&col)),
        ["wide-col-dark-many: frame-body@a and frame-body@b overlap"]
    );
    let spatial = state("wide", "spatial", Agents::Many, Extra::None);
    assert_eq!(spec::check(&m, &spec_for(&spatial)), Vec::<String>::new());
}

#[test]
fn a_part_outside_the_viewport_or_of_no_size_fails() {
    let mut m = good();
    m.parts[4].rect = [260.0, 890.0, 500.0, 28.0];
    m.parts[2].rect = [260.0, 20.0, 0.0, 28.0];
    let s = state("wide", "fit", Agents::Many, Extra::None);
    assert_eq!(
        spec::check(&m, &spec_for(&s)),
        [
            "wide-col-dark-many: frame-head@a has no size (0 x 28)",
            "wide-col-dark-many: frame-head@b at [260.0, 890.0, 500.0, 28.0] lies outside the 1400 x 900 viewport",
        ]
    );
}

#[test]
fn col_and_the_narrow_run_draw_leaves_of_a_dock_not_frames() {
    let leaves = |a: [f64; 4], b: [f64; 4]| Manifest {
        state: "narrow-col-dark-many".into(),
        viewport: [390.0, 844.0],
        parts: vec![
            part(Some("a"), Some("leaf-body"), a),
            part(Some("b"), Some("leaf-body"), b),
        ],
    };
    let side_by_side = leaves([0.0, 40.0, 320.0, 700.0], [320.0, 40.0, 320.0, 700.0]);
    // narrow forces col: the leaves are the cells whatever mode was chosen; no frame-head is asked for
    for mode in ["col", "fit", "spatial"] {
        assert!(
            spec::check(
                &side_by_side,
                &spec_for(&state("narrow", mode, Agents::Many, Extra::None))
            )
            .is_empty(),
            "{mode}"
        );
    }
    let mut wide = leaves([260.0, 40.0, 500.0, 700.0], [760.0, 40.0, 500.0, 700.0]);
    wide.viewport = [1400.0, 900.0];
    wide.parts
        .push(part(None, Some("agents-list"), [0.0, 0.0, 240.0, 900.0]));
    assert!(spec::check(
        &wide,
        &spec_for(&state("wide", "col", Agents::Many, Extra::None))
    )
    .is_empty());
    let on_top = leaves([0.0, 40.0, 320.0, 700.0], [100.0, 40.0, 320.0, 700.0]);
    assert_eq!(
        spec::check(
            &on_top,
            &spec_for(&state("narrow", "col", Agents::Many, Extra::None))
        ),
        ["narrow-col-dark-many: leaf-body@a and leaf-body@b overlap"]
    );
    // frames are no cells of the column view
    assert_eq!(
        spec::check(
            &good(),
            &spec_for(&state("wide", "col", Agents::Many, Extra::None))
        ),
        ["wide-col-dark-many: no leaf-body drawn"]
    );
}

#[test]
fn the_popup_state_requires_the_popup() {
    let s = state("wide", "spatial", Agents::One, Extra::Popup);
    let mut m = good();
    m.state = s.name();
    assert_eq!(
        spec::check(&m, &spec_for(&s)),
        ["wide-spatial-dark-one-popup: no action-popup drawn"]
    );
    m.parts.push(part(
        None,
        Some("action-popup"),
        [500.0, 300.0, 400.0, 260.0],
    ));
    assert!(spec::check(&m, &spec_for(&s)).is_empty());
}

#[test]
fn a_selector_names_parts_by_part_agent_or_key() {
    let p = part(Some("a"), Some("tile:terminal"), [0.0; 4]);
    assert!(
        p.is("tile:")
            && p.is("tile:terminal")
            && p.is("tile:@a")
            && !p.is("tile:@b")
            && !p.is("tile")
    );
    assert!(part(Some("a"), None, [0.0; 4]).is("@a"));
    assert_eq!(p.label(), "tile:terminal@a");
}

#[test]
fn the_manifest_reads_what_the_page_answers() {
    let v = serde_json::json!({"viewport": [390, 844], "parts": [{"agent": "a", "part": "frame-body", "rect": [0, 40, 390, 600]}]});
    let m = Manifest::of("narrow-col-dark-one", &v).unwrap();
    assert_eq!(
        (m.viewport, m.parts.len(), m.parts[0].label()),
        ([390.0, 844.0], 1, "frame-body@a".to_string())
    );
    assert!(Manifest::of("x", &serde_json::json!({"parts": []}))
        .unwrap_err()
        .to_string()
        .starts_with("x: the manifest's viewport"));
}

#[test]
fn a_blank_picture_fails_and_a_drawn_one_passes() {
    let blank = png::decode(BLANK).unwrap();
    assert_eq!((blank.w, blank.h), (40, 30));
    assert!(blank.blank());
    assert_eq!(
        spec::picture("wide-fit-dark-empty", &blank).unwrap(),
        "wide-fit-dark-empty: the picture is blank (100.0% one colour)"
    );
    let drawn = png::decode(DRAWN).unwrap();
    assert_eq!((drawn.w, drawn.h), (64, 48));
    assert!(!drawn.blank() && spec::picture("s", &drawn).is_none());
    // the frame's light pixels sit where the fixture drew them, through every row filter
    assert_eq!(
        &drawn.rgba[(10 * 64 + 9) * 4..(10 * 64 + 9) * 4 + 4],
        [200, 200, 220, 255]
    );
    assert_eq!(&drawn.rgba[..4], [20, 24, 40, 255]);
}

#[test]
fn the_png_reader_takes_stored_fixed_and_dynamic_blocks() {
    let stored = png::decode(STORED).unwrap();
    assert_eq!(&stored.rgba[..8], [0, 0, 255, 255, 255, 0, 0, 255]);
    assert!((stored.dominant_share() - 0.5).abs() < 1e-9);
    let fixed = png::decode(FIXED).unwrap();
    assert_eq!(
        fixed.rgba,
        [10, 20, 30, 255, 40, 50, 60, 255, 10, 20, 30, 255, 10, 20, 30, 255]
    );
    assert!(png::decode(b"not a png")
        .unwrap_err()
        .to_string()
        .contains("not a PNG"));
    let mut cut = DRAWN.to_vec();
    cut.truncate(DRAWN.len() - 40);
    assert!(png::decode(&cut).is_err());
}

#[test]
fn base64_decodes_what_cdp_sends() {
    assert_eq!(png::base64("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
    assert_eq!(png::base64("iVBORw0KGgo=").unwrap(), b"\x89PNG\r\n\x1a\n");
    assert!(png::base64("a$b").is_err());
}

#[test]
fn the_plan_names_every_axis_and_groups_by_agents() {
    let p = plan();
    let names: Vec<String> = p.iter().map(State::name).collect();
    for run in RUNS {
        for mode in MODES {
            for skin in SKINS {
                assert!(
                    names.contains(&format!("{run}-{mode}-{skin}-one")),
                    "{run}-{mode}-{skin}-one"
                );
            }
        }
    }
    for n in [
        "wide-fit-dark-empty",
        "wide-fit-dark-many",
        "wide-fit-dark-one-preview",
        "wide-spatial-dark-one-popup",
    ] {
        assert!(names.contains(&n.to_string()), "{n}");
    }
    let uniq: std::collections::BTreeSet<&String> = names.iter().collect();
    assert_eq!(uniq.len(), names.len(), "every state named once");
    assert!(
        p.windows(2).all(|w| w[0].agents <= w[1].agents),
        "agents only grow: no relaunch"
    );
    let one: Vec<&State> = p.iter().filter(|s| s.agents == Agents::One).collect();
    let popup = one.iter().position(|s| s.extra == Extra::Popup).unwrap();
    assert_eq!(
        popup,
        one.len() - 1,
        "the popup is the last state of its group"
    );
    assert_eq!(
        state("narrow", "fit", Agents::One, Extra::None).set_request(),
        serde_json::json!({"skin": "dark", "view_mode": "fit", "viewport": null})
    );
    assert_eq!(
        p.iter().filter(|s| s.run == "webkit").count(),
        9,
        "every webkit state is planned: three modes by three skins"
    );
    assert!(
        p.iter()
            .filter(|s| s.run == "webkit")
            .all(|s| s.extra == Extra::None),
        "no webkit state needs a Chrome step"
    );
}

#[test]
fn run_json_and_the_sheet_carry_every_state() {
    let records = vec![
        Record::captured("wide-fit-dark-one", vec![]),
        Record::captured(
            "wide-col-dark-many",
            vec!["wide-col-dark-many: frame-body@a and frame-body@b overlap".into()],
        ),
        Record::not_captured(
            "webkit-fit-dark-one",
            "the webkit run is a WebKitGTK window",
        ),
    ];
    let (ok, note) = report::verdict(&records);
    assert!(!ok);
    assert_eq!(
        note,
        "2 of 3 states captured, 1 spec problems\nwide-col-dark-many: frame-body@a and frame-body@b overlap\nwebkit-fit-dark-one: NOT CAPTURED: the webkit run is a WebKitGTK window"
    );
    assert!(report::verdict(&records[..1]).0);
    assert!(
        !report::verdict(&records[2..]).0,
        "nothing captured proves nothing"
    );
    let dir = crate::oslayer::mkdtemp("e2e-unit-capture-").unwrap();
    report::write(&dir, &records).unwrap();
    let run: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("run.json")).unwrap()).unwrap();
    assert_eq!(run["passed"], false);
    assert_eq!(
        run["states"][2]["reason"],
        "NOT CAPTURED: the webkit run is a WebKitGTK window"
    );
    assert_eq!(run["states"][0]["png"], "wide-fit-dark-one.png");
    let sheet = std::fs::read_to_string(dir.join("sheet.html")).unwrap();
    assert_eq!(sheet.matches("<figure").count(), 3);
    assert!(
        sheet.contains("<img src=\"wide-fit-dark-one.png\"")
            && sheet.contains("NOT CAPTURED: the webkit run")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The manifest's page side, run in node over a fake DOM: an agent's frame, a part drawn in its
/// frame body's shadow root (it belongs to the agent through the root's host), a part that is not
/// drawn (left out), and a page part of no agent.
#[test]
fn the_manifest_script_reads_drawn_parts_and_their_agents_through_shadow_roots() {
    let fake = r"
const el = (data, rect, parentNode, visible = true) => ({nodeType: 1, dataset: data, parentNode, shadowRoot: null,
  getBoundingClientRect: () => ({x: rect[0], y: rect[1], width: rect[2], height: rect[3]}), checkVisibility: () => visible});
const frame = el({agent: 'a'}, [10, 10, 300, 200], null);
const body = el({part: 'frame-body'}, [10, 40, 300, 170], frame);
const root = {nodeType: 11, host: body, parentNode: null};
const inner = el({part: 'terminal-input'}, [20, 50, 10, 10], root);
const hidden = el({part: 'pin'}, [0, 0, 0, 0], frame);
const list = el({part: 'agents-list'}, [0, 0, 240, 900], null);
const sel = (els) => ({querySelectorAll: (s) => s === '*' ? els : els.filter((e) => e.dataset.agent !== undefined || e.dataset.part !== undefined)});
body.shadowRoot = Object.assign(root, sel([inner]));
globalThis.document = sel([list, frame, body, hidden]);
globalThis.innerWidth = 1400; globalThis.innerHeight = 900;
";
    let script = format!(
        "{fake}\n(async () => {{ console.log(JSON.stringify(await {})); }})()",
        crate::ui::js::wrap(manifest::READ)
    );
    let out = std::process::Command::new("node")
        .arg("-e")
        .arg(&script)
        .output()
        .expect("node runs the page-side units");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let m = Manifest::of("s", &v["ok"]).unwrap_or_else(|e| panic!("{e}: {v}"));
    assert_eq!(m.viewport, [1400.0, 900.0]);
    let labels: Vec<String> = m.parts.iter().map(Part::label).collect();
    assert_eq!(
        labels,
        ["agents-list", "@a", "frame-body@a", "terminal-input@a"]
    );
}

#[test]
fn the_run_report_line_links_the_sheet() {
    let line = report::run_line("3/3 pass", std::path::Path::new("/art/capture"));
    assert_eq!(line, "3/3 pass — contact sheet: /art/capture/sheet.html");
    assert!(!line.contains('\n'), "SUMMARY.txt takes one line per test");
}

#[test]
fn the_set_request_goes_to_the_hook_and_its_refusal_comes_back() {
    let req = serde_json::json!({"skin": "dark"});
    let js = crate::browser::page_hook::set_js(&req);
    assert!(
        js.contains("window.__fantastic.set({\"skin\":\"dark\"})"),
        "{js}"
    );
    assert_eq!(
        crate::browser::page_hook::set_answer(
            &req,
            &serde_json::json!({"state": {"skin": "dark"}})
        )
        .unwrap(),
        serde_json::json!({"skin": "dark"})
    );
    let e =
        crate::browser::page_hook::set_answer(&req, &serde_json::json!({"error": "no such skin"}))
            .unwrap_err()
            .to_string();
    assert!(e.contains("no such skin") && e.contains("skin"), "{e}");
}
