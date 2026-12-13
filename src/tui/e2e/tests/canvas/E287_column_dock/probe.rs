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
            let dock = ui.at(&[Q::part("dock")]);
            r.set("1 the column view is one dock", ui.until(30.0, || dock.present()).await?);
            let a = ui.cell("c_a").frame().rect().await?.ok_or("no frame")?;
            let b = ui.cell("c_b").part("frame-head").rect().await?.or(ui.cell("c_b").frame().rect().await?).ok_or("no c_b")?;
            let (sx, sy) = (b.x + b.w / 2.0, b.y + 8.0);
            pg.mouse("mouseMoved", sx, sy, 0, 0).await?;
            pg.mouse("mousePressed", sx, sy, 1, 0).await?;
            for i in 1..=8 {
                let f = f64::from(i) / 8.0;
                pg.mouse("mouseMoved", sx + (a.x + a.w / 2.0 - sx) * f, sy + (a.y + a.h / 2.0 - sy) * f, 0, 0).await?;
            }
            pg.mouse("mouseReleased", a.x + a.w / 2.0, a.y + a.h / 2.0, 1, 0).await?;
            let tab = ui.at(&[Q::keyed("tab:")]);
            r.set("2 a centre drop makes tabs in the column", ui.until(20.0, || tab.present()).await?);
            let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
            r.set("3 no page errors", errors.is_empty());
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
