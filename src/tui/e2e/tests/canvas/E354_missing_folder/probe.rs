//! E354 missing_folder — a preview pinned to a file whose folders are not there yet (#121), and an
//! open store view that must not read again on its own reads (#506).
//!
//! Why whole product: the folders appear on a real disk, the file agent's watch moves down to them
//! and the change crosses the kernel and the page's socket to the preview; and only a real kernel
//! mirrors a view's own call back to the page that watches the agent, which is what a chain of
//! reads feeds on.
//!
//! One page with two cells: the file view [`FILE`], pinned to [`PATH`], and the empty store
//! [`STORE`].
//! 1. the preview says that the file is not there;
//! 2. the folders and the file are made: the text shows;
//! 3. the file is written again: the new text shows;
//! 4. calls to the store that change nothing (their copies reach the page): the view sends no read;
//! 5. one row is appended from outside the page: it is drawn, for one or two reads;
//! 6. the page was never loaded again and logged no error.
//!
//! The reads are the `dump` frames the page sends to the store, off Chrome's network events. The
//! count is read once the page has shown a change of the preview's file made after the step
//! ([`mark`]): the socket hands events on in order, so everything about the store came before it.

use fantastic_e2e::browser::host_view::{lines, shown, until_line};
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe {
    id: "missing_folder",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
const FILE: &str = "e354_file";
const STORE: &str = "e354_store";
/// The store view's name in its markup ([`lines`]).
const VIEW: &str = "store";
/// The first folder of [`PATH`]: nothing of it is on the disk at the start.
const TOP: &str = "new";
/// The file the preview is pinned to.
const PATH: &str = "new/deep/file.txt";
const FILE_VERBS: [&str; 6] = [
    "list",
    "read",
    "watch_path",
    "unwatch_path",
    "watch",
    "read_stream",
];
/// How many calls that change nothing are made to the store in step 4.
const IDLE_CALLS: usize = 3;
/// The most reads one change may cost (#506: one in flight, one queued).
const MOST_READS: usize = 2;

/// What the file holds at its `n`th writing.
fn version(n: usize) -> String {
    format!("e354 version {n}")
}

/// How many of the socket frames `log` holds ([`Page::ws_log`]) are the page's `dump` to `store`.
fn dumps(log: &[String], store: &str) -> usize {
    let target = format!("\"target\":{}", json!(store));
    log.iter()
        .filter(|l| {
            l.contains("webSocketFrameSent")
                && l.contains(&target)
                && l.contains("\"type\":\"dump\"")
        })
        .count()
}

/// The reads the page has sent to the store since the count began.
fn reads(pg: &Page) -> usize {
    dumps(&pg.ws_log().unwrap_or_default(), STORE)
}

/// Whether the preview shows the file's `n`th writing within `secs`.
async fn shows(pg: &Page, n: usize, secs: f64) -> Result<bool> {
    let ui = Ui::new(pg);
    ui.until(secs, || async {
        Ok(ui
            .preview_text(FILE)
            .await?
            .is_some_and(|t| t.contains(&version(n))))
    })
    .await
}

/// The preview's file written the `n`th time, until the page shows it: the page has then heard
/// every event that came before.
async fn mark(rig: &Rig, pg: &Page, n: usize) -> Result<()> {
    std::fs::write(rig.proj.join(PATH), version(n))?;
    if shows(pg, n, 30.0).await? {
        Ok(())
    } else {
        Err(format!("the preview never showed {:?}", version(n)).into())
    }
}

/// A call to the store from outside the page; a refusal is an error.
async fn store_call(rig: &Rig, payload: Value) -> Result<()> {
    let got = rig.cell_call(STORE, payload.clone()).await?;
    match got.get("error") {
        Some(e) => Err(format!("{STORE} {payload}: {e}").into()),
        None => Ok(()),
    }
}

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let cell = ui.cell(FILE);
    // a page loaded again would lose this
    pg.js("(window.__e354 = true)").await?;

    // #121: the file, and the folders above it, are not there
    let missing = ui
        .until(30.0, || async {
            Ok(cell
                .text()
                .await?
                .is_some_and(|t| t.contains("does not exist")))
        })
        .await?;
    info.insert("missing".into(), json!(cell.text().await?));
    r.set(
        "1 the preview says that its file is not there, and shows no text",
        missing && ui.preview_text(FILE).await?.is_none(),
    );
    let file = rig.proj.join(PATH);
    std::fs::create_dir_all(file.parent().ok_or("the file has a folder")?)?;
    std::fs::write(&file, version(1))?;
    let came = shows(pg, 1, 30.0).await?;
    info.insert("came".into(), json!(cell.text().await?));
    r.set(
        "2 the folders and the file are made: the preview shows the text",
        came,
    );
    if !came {
        // the steps below read the count off this preview
        return Ok(());
    }
    std::fs::write(&file, version(2))?;
    r.set(
        "3 the file is written again: the preview shows the new text",
        shows(pg, 2, 30.0).await?,
    );

    // #506: the store view is drawn, its first read answered
    if !until_line(pg, VIEW, |t| t == "no rows yet", 30.0).await? {
        return Err("the store view never drew the empty store".into());
    }
    pg.keep_ws_log();
    pg.cdp("Network.enable", json!({})).await?;
    for _ in 0..IDLE_CALLS {
        store_call(rig, json!({"type": "dump"})).await?;
    }
    mark(rig, pg, 3).await?;
    let idle = reads(pg);
    r.set(
        "4 while the store does not change, its open view sends no read",
        idle == 0,
    );
    store_call(
        rig,
        json!({"type": "append", "rows": [{"id": 1, "content": "row 1"}]}),
    )
    .await?;
    let drawn = until_line(pg, VIEW, |t| t == "OWNERS · 1 · 1 rows", 30.0).await?;
    mark(rig, pg, 4).await?;
    let cost = reads(pg) - idle;
    pg.cdp("Network.disable", json!({})).await?;
    shown(info, "store_view", &lines(pg, VIEW).await?);
    info.insert("reads".into(), json!({"idle": idle, "one_row": cost}));
    r.set(
        &format!("5 one new row is drawn, for 1 to {MOST_READS} reads"),
        drawn && (1..=MOST_READS).contains(&cost),
    );

    let same = pg.js_true("window.__e354 === true").await?;
    let errs = page_errors(&pg.logs());
    r.set(
        "6 the page was never loaded again and logged no error",
        same && errs.is_empty(),
    );
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    // the store has no way to be made by the page: it is seeded; the file view is made as the page makes one
    let store = json!({"id": STORE, "handler_module": "ram_store.tools", "x": 40, "y": 40, "w": 520, "h": 360});
    rig.init(&[store], &[], false).await?;
    if rig.proj.join(TOP).exists() {
        return Err(format!("{TOP} is in the fresh project already").into());
    }
    let view = json!({"id": FILE, "handler_module": "file_bridge.tools", "view": "file", "bridge": "files", "path": PATH, "display_name": FILE,
        "can": {"files": {"call": FILE_VERBS}}, "x": 600, "y": 40, "w": 520, "h": 360});
    reset::create(rig, CANVAS, &view).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pages_own_reads_of_the_store_are_counted() {
        let log: Vec<String> = [
            r#"1.0 Network.webSocketFrameSent 70 {"type":"call","target":"s","payload":{"type":"dump"},"id":"c1"}"#,
            r#"1.1 webSocketFrameSent 70 {"type":"call","target":"s","payload":{"type":"dump"},"id":"c2"}"#,
            // the copy of a call that comes back, a call of another verb, another agent's
            r#"1.2 webSocketFrameReceived 70 {"type":"event","src":"s","payload":{"type":"dump"}}"#,
            r#"1.3 webSocketFrameSent 70 {"type":"call","target":"s","payload":{"type":"search"},"id":"c3"}"#,
            r#"1.4 webSocketFrameSent 70 {"type":"call","target":"s2","payload":{"type":"dump"},"id":"c4"}"#,
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(dumps(&log, "s"), 2);
        assert_eq!(dumps(&log, "s2"), 1);
        assert_eq!(dumps(&[], "s"), 0);
    }
}
