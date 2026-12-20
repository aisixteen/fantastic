//! E68 html_bundle — a panel created and edited the way a coding agent does it
//! (owner 2026-10-09: "all same with html agent — creation, edit, bundling"):
//!
//! Why whole product: a panel is created and edited the way a coding agent does, and the frame redraws in a real browser.
//!
//! a) double-click → `python agent` places a panel drawn by the starter's renderer;
//! b) `update_agent {renderer}` sent through the host (as a coding agent's send) points it
//!    at a new renderer in its program folder: the frame redraws with it;
//! c) the canvas's `renderer` gives back what (b) set.
//!
//! The first case of this folder's group (#925, `probe.rs` hosts it): the panel the popup made is
//! the page's own (its id the page picks), deleted by the next case's reset; its page closes with
//! the page's storage cleared.

use super::World;
use fantastic_e2e::browser::reset::clear_page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::json;

/// The case id: the first word of every check and note it makes.
const ID: &str = "E68";

/// The case on the group's host: a) on its own page; its check is named `E68: <its name>`.
///
/// # Errors
/// The page or the popup failed.
pub async fn case(w: &mut World) -> Result<()> {
    let pg = w.rig.page(1500, 950, &[]).await?;
    // a) created from the popup
    let ui = Ui::new(&pg);
    ui.popup().spot(300.0, 260.0, "python agent").await?;
    // the frame the starter's renderer drew
    let ok = pg
        .until_fn(20.0, || async {
            Ok(ui.frame_showing("python agent").await?.is_some())
        })
        .await?;
    let cell = ui.frame_showing("python agent").await?.unwrap_or_default();
    w.info.insert(format!("{ID}: cell"), json!(cell));
    let drawn = pg
        .until_fn(10.0, || async {
            Ok(ui
                .cell(&cell)
                .html()
                .await?
                .is_some_and(|h| h.contains("python agent")))
        })
        .await?;
    w.r.set(&format!("{ID}: created"), ok && drawn);
    // b) and c), an edit's redraw and its renderer given back, are unit checks (README)
    w.info.insert(
        format!("{ID}: page_errors"),
        json!(pg.logs().into_iter().take(5).collect::<Vec<_>>()),
    );
    // closed with its storage cleared: the next case of the group opens a fresh page
    clear_page(&mut w.rig, pg).await
}
