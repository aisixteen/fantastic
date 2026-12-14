//! E287 column_dock — the column view as a dock (#1099).
//!
//! Why whole product: the column view and its drag zones are drawn by the page from real pointer drags.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::{Ui, Q};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "column_dock", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const TICKER: &str = "import time\nn = 0\nwhile True:\n    n += 1\n    print(f\"TICK {n}\", flush=True)\n    time.sleep(0.2)\n";
const CANVAS: &str = "canvas_root";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.page_hook = true;
    rig.view = Some("col".to_string());
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        let mut argvs = Vec::new();
        for (i, c) in ["c_a", "c_b"].iter().enumerate() {
            let (rec, argv) = term_cell(c, "ticker.py", [40 + 440 * i as i64, 60, 420, 300]);
            rig.seed(CANVAS, &rec).await?;
            argvs.push((*c, argv));
        }
        for (c, argv) in argvs {
            rig.start_term(c, &argv).await?;
        }
        let pg = rig.page(1400, 900, &[]).await?;
        let ui = Ui::new(&pg);
        let body: Result<()> = async {
            let canvas = ui.canvas();
            ui.until(30.0, || canvas.present()).await?;
            // the sidebar fills its lists after the canvas and takes its width from the column view: the drag is measured after
            ui.until(30.0, || async { Ok(!ui.kernels_list().rows().await?.is_empty() && !ui.agents_list().rows().await?.is_empty()) }).await?;
            let dock = ui.dock();
            r.set("1 the column view is one dock", ui.until(30.0, || dock.present()).await?);
            let both = ui.until(30.0, || async { Ok(ui.leaves().await? == ["c_a", "c_b"]) }).await?;
            let (a, b) = (ui.leaf("c_a").rect().await?, ui.leaf("c_b").rect().await?);
            let side_by_side = a.zip(b).is_some_and(|(a, b)| (a.y - b.y).abs() < 1.0 && a.x < b.x);
            r.set("2 every cell is a column, side by side, in the canvas's order", both && side_by_side && ui.frames().await?.is_empty());
            info.insert("columns".into(), json!([a.map(|r| [r.x, r.y, r.w, r.h]), b.map(|r| [r.x, r.y, r.w, r.h])]));
            // c_b's head dragged onto the centre of c_a's column
            let (a, h) = (ui.leaf("c_a").rect().await?.ok_or("no c_a column")?, ui.at(&[Q::of("c_b", "leaf"), Q::part("leaf-head")]).rect().await?.ok_or("no c_b head")?);
            let (sx, sy) = (h.x + h.w / 2.0, h.y + h.h / 2.0);
            let (tx, ty) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
            pg.mouse("mouseMoved", sx, sy, 0, 0).await?;
            pg.mouse("mousePressed", sx, sy, 1, 0).await?;
            for i in 1..=8 {
                let f = f64::from(i) / 8.0;
                pg.mouse("mouseMoved", sx + (tx - sx) * f, sy + (ty - sy) * f, 0, 0).await?;
            }
            pg.mouse("mouseReleased", tx, ty, 1, 0).await?;
            let tabbed = ui.until(20.0, || async { Ok(ui.tabs().await? == ["c_a", "c_b"]) }).await?;
            r.set("3 a centre drop makes tabs inside the column", tabbed);
            info.insert("tabs".into(), json!(ui.tabs().await?));
            let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
            r.set("4 no page errors", errors.is_empty());
            info.insert("page_errors".into(), json!(errors));
            Ok(())
        }
        .await;
        rig.close_page(pg).await?;
        body
    }
    .await;
    rig.stop().await;
    res?;
    let _: Option<Value> = None;
    Ok(r.finish(&mut rig, info, 3000))
}
