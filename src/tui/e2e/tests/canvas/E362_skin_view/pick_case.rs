//! THE VIEW OF AN AGENT THAT PICKS ONE OF ITS LIST (#1462, #1463), in a real page: E362 plays it on the skin agent, E363
//! on the background agent (see their READMEs). What a view says is compared with the agent's own `reflect`, and each
//! pick with what the page wears.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::{Page, Rect};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const CANVAS: &str = "canvas_root";
/// The two sizes of the agent's cell.
const SMALL: [i64; 4] = [40, 40, 300, 560];
const LARGE: [i64; 4] = [40, 40, 900, 560];

/// The agent played with: its id, which is its record's field too, and its list's key in the reflect.
pub struct Picks {
    pub id: &'static str,
    pub list: &'static str,
    /// The name in use when the record picks none, in a plain browser tab.
    pub default: &'static str,
    /// The name picked with the keyboard, and the one another caller picks.
    pub by_key: &'static str,
    pub by_other: &'static str,
}

impl Picks {
    /// Whether the page wears `name`: the skin by its name; a background by what it is drawn with (the light on a
    /// canvas of its own, or by css where the browser would draw it without a graphics chip; an image by css, a scene in
    /// the page's GL).
    async fn worn(&self, ui: &Ui<'_>, name: &str) -> Result<bool> {
        if self.id == "skin" {
            return Ok(ui.skin().await?.as_deref() == Some(name));
        }
        let (css, flow) = (ui.bg_css().await?, ui.bg_flow().await?);
        Ok(ui.bg_drawn().await? == "drawn"
            && match name {
                "light" => flow != css.contains("radial-gradient"),
                "halftone" => !flow && css.contains("halftone.webp"),
                _ => !flow && css.is_empty(),
            })
    }

    /// What the view has to say, asked of the agent now.
    async fn wanted(&self, rig: &Rig) -> Result<Value> {
        let r = rig.cell_call(self.id, json!({"type": "reflect"})).await?;
        let list = r[self.list]
            .as_array()
            .ok_or_else(|| format!("{}: {r}", self.id))?;
        let picked = r[self.id].as_str();
        let used = picked.unwrap_or(self.default);
        let note = list.iter().find(|x| x["name"] == used).map(|x| &x["note"]);
        Ok(json!({
            "title": used,
            "pill": if picked.is_some() { "Picked" } else { "Default" },
            "note": note,
            "count": list.len().to_string(),
            "names": list.iter().map(|x| x["name"].clone()).collect::<Vec<_>>(),
            "in use": [used],
        }))
    }

    /// What the view says.
    async fn drawn(&self, ui: &Ui<'_>) -> Result<Value> {
        let v = ui.facts(self.id);
        let names = v.keys("pick").await?;
        let mut used = Vec::new();
        for n in &names {
            if v.part(&format!("pick:{n}"))
                .attr("aria-pressed")
                .await?
                .as_deref()
                == Some("true")
            {
                used.push(n.clone());
            }
        }
        Ok(json!({
            "title": v.title().text().await?,
            "pill": v.pill("pick").text().await?,
            "note": v.title().eval("(e) => e.nextElementSibling?.textContent ?? null").await?,
            "count": v.count(&format!("{}s", self.id)).text().await?,
            "names": names,
            "in use": used,
        }))
    }

    /// The view comes to say what the agent answers, and the page wears it: both, for the run's record.
    async fn agrees(&self, rig: &Rig, ui: &Ui<'_>) -> Result<(bool, Value)> {
        let want = self.wanted(rig).await?;
        let name = want["title"].as_str().unwrap_or_default().to_string();
        let ok = ui
            .until(15.0, || async {
                Ok(self.drawn(ui).await? == want && self.worn(ui, &name).await?)
            })
            .await?;
        Ok((ok, json!({"agent": want, "view": self.drawn(ui).await?})))
    }

    /// The button of `name`, scrolled to.
    async fn reach(&self, pg: &Page, ui: &Ui<'_>, name: &str) -> Result<()> {
        ui.facts(self.id)
            .part(&format!("pick:{name}"))
            .eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
            .await?;
        pg.settled().await
    }

    /// A press on `name`: the record holds it, the view marks it, the page wears it.
    async fn picks(&self, rig: &Rig, pg: &Page, ui: &Ui<'_>, name: &str) -> Result<Value> {
        self.reach(pg, ui, name).await?;
        ui.facts(self.id)
            .part(&format!("pick:{name}"))
            .click()
            .await?;
        self.took(rig, ui, name).await
    }

    /// `name` came to be the pick: in the record, in the view and on the page.
    async fn took(&self, rig: &Rig, ui: &Ui<'_>, name: &str) -> Result<Value> {
        let held = ui
            .until(15.0, || async {
                Ok(self.wanted(rig).await?["title"] == name)
            })
            .await?;
        let (ok, seen) = self.agrees(rig, ui).await?;
        Ok(
            json!({"name": name, "ok": held && ok && seen["view"]["pill"] == "Picked", "seen": seen["view"]["in use"]}),
        )
    }

    /// The record's pick written by another caller; null: none.
    async fn set(&self, rig: &Rig, id: &str, pick: Value) -> Result<()> {
        let mut p = json!({"type": "update_agent", "id": id});
        p[id] = pick;
        let r = rig.page_call(CANVAS, "kernel", p).await?;
        match r.get("error") {
            Some(e) => Err(format!("update {id}: {e}").into()),
            None => Ok(()),
        }
    }

    /// The pictures of the cell from its top, in both skins, the pointer away from it.
    async fn pictures(&self, rig: &Rig, pg: &Page, ui: &Ui<'_>, size: &str) -> Result<()> {
        ui.facts(self.id)
            .title()
            .eval("(e) => (e.scrollIntoView({block: 'end'}), true)")
            .await?;
        pg.mouse("mouseMoved", 1390.0, 880.0, 0, 0).await?;
        for skin in ["day", "night", "dark"] {
            self.set(rig, "skin", json!(skin)).await?;
            ui.expect(&format!("the {skin} skin"), 10.0, || async {
                Ok(ui.skin().await?.as_deref() == Some(skin))
            })
            .await?;
            self.agrees(rig, ui).await?;
            pg.settled().await?;
            let Rect { x, y, w, h, .. } = ui
                .cell(self.id)
                .frame()
                .rect()
                .await?
                .ok_or("no cell to picture")?;
            let shot = pg
                .cdp("Page.captureScreenshot", json!({"format": "png", "clip": {"x": x - 12.0, "y": y - 12.0, "width": w + 24.0, "height": h + 24.0, "scale": 2}}))
                .await?;
            std::fs::write(
                rig.art.join(format!("{}-{size}-{skin}.png", self.id)),
                png::base64(shot["data"].as_str().unwrap_or_default())?,
            )?;
        }
        Ok(())
    }

    /// Whether the cell holds its view without a sideways scroll.
    async fn fits(&self, ui: &Ui<'_>) -> Result<bool> {
        Ok(ui
            .cell(self.id)
            .overflows()
            .await?
            .is_some_and(|[across, _]| !across))
    }

    async fn view(
        &self,
        rig: &Rig,
        pg: &Page,
        r: &mut Checks,
        info: &mut Map<String, Value>,
    ) -> Result<()> {
        let ui = Ui::new(pg);
        let title = ui.facts(self.id).title();
        ui.expect("the agent's view", 30.0, || title.present())
            .await?;
        let (ok, seen) = self.agrees(rig, &ui).await?;
        let default = seen["view"]["pill"] == "Default" && seen["view"]["title"] == self.default;
        r.set(
            "1 the list, the notes and the one in use are what the agent answers",
            ok && default,
        );
        let names: Vec<String> = serde_json::from_value(seen["agent"]["names"].clone())?;
        info.insert("first".into(), seen);
        if self.id == "skin" {
            self.samples(rig, &ui, r, info).await?;
        }
        let small = self.fits(&ui).await?;

        let mut picked = Vec::new();
        for name in &names {
            picked.push(self.picks(rig, pg, &ui, name).await?);
        }
        r.set(
            "2 a click on each picks it: the record holds it, the view marks it, the page wears it",
            !picked.is_empty() && picked.iter().all(|p| p["ok"] == json!(true)),
        );
        info.insert("picked".into(), json!(picked));

        self.reach(pg, &ui, self.by_key).await?;
        let key = ui.facts(self.id).part(&format!("pick:{}", self.by_key));
        key.focus().await?;
        pg.enter().await?;
        let by_key = self.took(rig, &ui, self.by_key).await?;
        let focus = key
            .eval("(e) => e.getRootNode().activeElement === e")
            .await?;
        r.set(
            "3 Enter picks too, and the keyboard stays where it is",
            by_key["ok"] == json!(true) && focus == json!(true),
        );
        info.insert("by key".into(), json!({"pick": by_key, "focus": focus}));

        self.set(rig, self.id, json!(self.by_other)).await?;
        let other = self.took(rig, &ui, self.by_other).await?;
        self.set(rig, self.id, Value::Null).await?;
        let (ok, none) = self.agrees(rig, &ui).await?;
        r.set(
            "4 the view follows the record another caller changes, and one that picks none",
            other["ok"] == json!(true)
                && ok
                && none["view"]["pill"] == "Default"
                && none["view"]["title"] == self.default,
        );
        info.insert("by another".into(), json!([other, none]));
        self.pictures(rig, pg, &ui, "small").await?;

        let [x, y, w, h] = LARGE;
        rig.move_cell(CANVAS, self.id, &json!({"x": x, "y": y, "w": w, "h": h}))
            .await?;
        ui.expect("the large cell", 10.0, || async {
            Ok(ui
                .cell(self.id)
                .size()
                .await?
                .is_some_and(|[w, _]| w > 800.0))
        })
        .await?;
        let (ok, _) = self.agrees(rig, &ui).await?;
        let click = self.picks(rig, pg, &ui, self.by_other).await?;
        let large = self.fits(&ui).await?;
        self.pictures(rig, pg, &ui, "large").await?;
        r.set(
            "5 the large cell says the same and picks too, and neither size scrolls sideways",
            ok && click["ok"] == json!(true) && small && large,
        );
        info.insert(
            "fits".into(),
            json!({"small": small, "large": large, "click": click}),
        );

        if self.id == "skin" {
            self.day_and_night(rig, pg, &ui, r, info).await?;
        }

        let errors = page_errors(&pg.logs());
        r.set("6 the page has no error", errors.is_empty());
        info.insert("console".into(), json!(errors));
        Ok(())
    }

    /// THE PAGE'S OWN SWITCH: each press turns the page, the agent's record and the view; what it says is where the next
    /// press leads; a page opened anew, and one as narrow as a phone, wear the pick and turn it too.
    async fn day_and_night(
        &self,
        rig: &Rig,
        pg: &Page,
        ui: &Ui<'_>,
        r: &mut Checks,
        info: &mut Map<String, Value>,
    ) -> Result<()> {
        self.set(rig, self.id, Value::Null).await?;
        self.agrees(rig, ui).await?;
        let mut seen = vec![
            json!({"says": ui.canvas().theme_switch().attr("aria-label").await?, "grounds": ui.ground().await?}),
        ];
        for (width, height, name) in [
            (1400, 900, "day"),
            (1400, 900, "night"),
            (1400, 900, "day"),
            (390, 844, "night"),
        ] {
            pg.viewport(width, height).await?;
            pg.settled().await?;
            ui.canvas().theme_switch().click().await?;
            let ok = ui
                .until(15.0, || async {
                    Ok(self.wanted(rig).await?["title"] == name
                        && ui.skin().await?.as_deref() == Some(name))
                })
                .await?;
            seen.push(json!({"name": name, "ok": ok, "says": ui.canvas().theme_switch().attr("aria-label").await?, "grounds": ui.ground().await?}));
        }
        // the page opened anew has nothing of the old one
        pg.js("(globalThis.__before = true, setTimeout(() => location.reload(), 0), true)")
            .await?;
        let kept = ui
            .until(30.0, || async {
                Ok(
                    pg.js("globalThis.__before === undefined").await? == json!(true)
                        && ui.skin().await?.as_deref() == Some("night"),
                )
            })
            .await?;
        pg.viewport(1400, 900).await?;
        let says: Vec<&str> = seen.iter().filter_map(|s| s["says"].as_str()).collect();
        r.set(
            "7 the page's own switch turns day to night and back, wide and narrow, and a reload keeps it",
            kept && seen[1..].iter().all(|s| s["ok"] == json!(true))
                && says == ["Day theme", "Night theme", "Day theme", "Night theme", "Day theme"]
                && seen[1]["grounds"] != seen[2]["grounds"],
        );
        info.insert("day and night".into(), json!({"steps": seen, "kept": kept}));
        Ok(())
    }

    /// Each skin's sample is painted with that skin's own page colour.
    async fn samples(
        &self,
        rig: &Rig,
        ui: &Ui<'_>,
        r: &mut Checks,
        info: &mut Map<String, Value>,
    ) -> Result<()> {
        let reply = rig.cell_call(self.id, json!({"type": "reflect"})).await?;
        let mut seen = Vec::new();
        for s in reply[self.list].as_array().into_iter().flatten() {
            let name = s["name"].as_str().unwrap_or_default();
            let v = &s["tokens"]["color"]["page"]["bg"]["$value"];
            let rgb = u32::from_str_radix(
                v["hex"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_start_matches('#'),
                16,
            )?;
            let [_, red, green, blue] = rgb.to_be_bytes();
            let want = match v["alpha"].as_f64() {
                None => format!("rgb({red}, {green}, {blue})"),
                Some(a) => format!("rgba({red}, {green}, {blue}, {a})"),
            };
            let got = ui
                .facts(self.id)
                .part(&format!("sample:{name}"))
                .style("background-color")
                .await?;
            seen.push(json!({"name": name, "token": want, "drawn": got}));
        }
        r.set(
            "1b each skin's sample is painted with its own colours",
            seen.len() == 5 && seen.iter().all(|s| s["token"] == s["drawn"]),
        );
        info.insert("samples".into(), json!(seen));
        Ok(())
    }

    /// The whole case: the seeded agent, moved under the main canvas, is a cell of it.
    pub async fn play(
        &self,
        rig: &mut Rig,
        r: &mut Checks,
        info: &mut Map<String, Value>,
    ) -> Result<()> {
        rig.build(&[], None).await?;
        rig.make_home()?;
        rig.init(&[], &[], false).await?;
        rig.adopt(&[self.id]).await?;
        let [x, y, w, h] = SMALL;
        rig.move_cell(CANVAS, self.id, &json!({"x": x, "y": y, "w": w, "h": h}))
            .await?;
        reset::hide_except(rig, CANVAS, &[self.id]).await?;
        let rp = rig.page(1400, 900, &[]).await?;
        let res = self.view(rig, &rp, r, info).await;
        reset::clear_page(rig, rp).await?;
        res
    }
}
