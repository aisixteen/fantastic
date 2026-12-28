//! E354 missing_folder — a preview pinned to a file whose folders are not there yet (#121).
//!
//! Why whole product: the folders appear on a real disk, the file agent's watch moves down to them
//! and the change crosses the kernel and the page's socket to the preview.
//!
//! One page with one cell: the file view [`FILE`], pinned to [`PATH`].
//! 1. the preview says that the file is not there;
//! 2. the folders and the file are made: the text shows;
//! 3. the file is written again: the new text shows;
//! 4. the page was never loaded again and logged no error.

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

/// What the file holds at its `n`th writing.
fn version(n: usize) -> String {
    format!("e354 version {n}")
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
    std::fs::write(&file, version(2))?;
    r.set(
        "3 the file is written again: the preview shows the new text",
        shows(pg, 2, 30.0).await?,
    );

    let same = pg.js_true("window.__e354 === true").await?;
    let errs = page_errors(&pg.logs());
    r.set(
        "4 the page was never loaded again and logged no error",
        same && errs.is_empty(),
    );
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    if rig.proj.join(TOP).exists() {
        return Err(format!("{TOP} is in the fresh project already").into());
    }
    let view = json!({"id": FILE, "handler_module": "file_bridge.tools", "view": "file", "bridge": "files", "path": PATH, "display_name": FILE,
        "can": {"files": {"call": FILE_VERBS}}, "x": 40, "y": 40, "w": 520, "h": 360});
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
