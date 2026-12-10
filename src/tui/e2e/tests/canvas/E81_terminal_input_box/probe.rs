//! E81 terminal_input_box — what is typed into a terminal cell reaches its
//! program ONCE (owner 2026-10-16: a line typed into `claude` came out repeated
//! from its start). xterm keeps every typed character in its hidden textarea until
//! Enter, Ctrl-C or blur, so an OS text service working on that box (Safari's inline
//! suggestions, Writing Tools) could hand the whole line back as new input:
//!
//! Why whole product: what is typed in a real browser's hidden textarea reaches a real PTY program exactly once.
//!
//! a) a terminal cell runs REC, which logs every read of its raw stdin;
//! b) keys typed one by one reach REC once each, and the box is empty after them;
//! c) the box carries `writingsuggestions="false"` and `autocomplete="off"`;
//! d) an input method's composition, then its commit, reaches REC once, and the
//!    box is empty after it.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::{raw_tty_py, screen_head, term_cell};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "terminal_input_box", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const REC_BODY: &str = r#"import os, sys
sys.stdout.write("READY\r\n")
sys.stdout.flush()
while True:
    b = os.read(0, 4096)
    with open("keys.log", "ab") as f:
        f.write(b)
"#;
const CELL: &str = "cell_rec";
const TYPED: &str = "MACHINE AGAIN TWO";
const COMMIT: &str = "SEVEN EIGHT";

fn boxsel() -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{CELL}\"] .frame-body').shadowRoot.querySelector('.xterm-helper-textarea')")
}

fn ready() -> String {
    format!(
        "(()=>{{const f=document.querySelector('.agent-frame[data-id=\"{CELL}\"] .frame-body'); const t=f&&f.xterm; if(!t) return false; const l=t.buffer.active.getLine(0); return !!l && l.translateToString(true).includes('READY');}})()"
    )
}

fn got(log: &std::path::Path) -> String {
    std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

async fn drive(rig: &mut Rig, log: &std::path::Path, r: &mut Vec<(&'static str, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let up = pg.until(&ready(), 20.0).await?;
    r.push(("ready", up));
    if !up {
        // what the terminal shows instead (the guest's traceback, a prompt)
        info.insert("screen".into(), pg.js(&screen_head(CELL, 12)).await?);
    }
    let bx = boxsel();
    pg.js(&format!("{bx}.focus()")).await?;
    // one key at a time, as a person types: the next key goes once the program has written the
    // last one (the file's own events); a key delivered twice shows as an extra byte after
    for (i, ch) in TYPED.chars().enumerate() {
        let s = ch.to_string();
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "text": s, "key": s, "unmodifiedText": s})).await?;
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": s})).await?;
        fantastic_e2e::fswatch::until(log, || got(log).len() > i, 10.0).await;
    }
    pg.settled().await?;
    let typed = got(log);
    info.insert("typed".into(), json!(typed));
    info.insert("box_after_typing".into(), pg.js(&format!("{bx}.value")).await?);
    r.push(("typed_once", typed == TYPED));
    r.push(("box_empty_after_typing", info["box_after_typing"] == json!("")));
    info.insert("attrs".into(), pg.js(&format!("[{bx}.getAttribute('writingsuggestions'),{bx}.getAttribute('autocomplete')]")).await?);
    r.push(("text_services_off", info["attrs"] == json!(["false", "off"])));
    let n = got(log).len();
    for h in ["SEV", "SEVEN", COMMIT] {
        pg.cdp("Input.imeSetComposition", json!({"text": h, "selectionStart": h.len(), "selectionEnd": h.len()})).await?;
    }
    pg.cdp("Input.insertText", json!({"text": COMMIT})).await?;
    fantastic_e2e::fswatch::until(log, || got(log).len() >= n + COMMIT.len(), 10.0).await;
    pg.settled().await?;
    let all = got(log);
    let committed = all.get(n..).unwrap_or("").to_string();
    info.insert("box_after_commit".into(), pg.js(&format!("{bx}.value")).await?);
    r.push(("commit_once", committed == COMMIT));
    info.insert("committed".into(), json!(committed));
    r.push(("box_empty_after_commit", info["box_after_commit"] == json!("")));
    info.insert("page_errors".into(), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("rec.py"), format!("{}{REC_BODY}", raw_tty_py()))?;
    let log = rig.proj.join("keys.log");
    let mut r: Vec<(&'static str, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "rec.py", [40, 40, 600, 300]);
        rig.init(&[cell], &[], false).await?;
        info.insert("start".into(), rig.start_term(CELL, &argv).await?);
        drive(&mut rig, &log, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let note = if ok {
        "typed and committed text reach the program once; the box stays empty".to_string()
    } else {
        format!("failed: {} · {}", r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect::<Vec<_>>().join(", "), Value::Object(info.clone()))
    };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_and_ready_reads_name_the_cell() {
        assert!(boxsel().contains("cell_rec"));
        assert!(ready().contains("READY"));
    }

    #[test]
    fn the_guest_logs_what_it_reads() {
        assert!(REC_BODY.contains("keys.log"));
    }
}
