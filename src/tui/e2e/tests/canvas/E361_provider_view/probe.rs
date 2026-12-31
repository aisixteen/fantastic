//! E361 provider_view — A MODEL PROVIDER'S OWN VIEW (#1461): see README.
//!
//! Why whole product: the view is served by each backend's bundle, mounted by the page into a cell, and follows a record.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::{Page, Rect};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe {
    id: "provider_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The configured provider, the one that lacks something, and the one whose server names its model.
const SERVER: &str = "server";
const ENGINE: &str = "engine";
const PLAIN: &str = "plain";
const HEIGHT: i64 = 640;

/// `n` as the view writes a count: its thousands apart.
fn thousands(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The facts the view of a provider has to show of its reflect `r`; `missing`: what the case left out of its record.
fn facts_of(r: &Value, missing: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    for k in missing {
        out.insert(format!("missing:{k}"), json!(true));
    }
    for k in [
        "endpoint",
        "tokenizer",
        "memory_store_id",
        "server_dialect",
        "effort",
    ] {
        if let Some(v) = r[k].as_str() {
            out.insert(k.into(), json!(v));
        }
    }
    if let Some(c) = r["command"].as_array() {
        let words: Vec<&str> = c.iter().filter_map(Value::as_str).collect();
        out.insert("command".into(), json!(words.join(" ")));
    } else {
        let key = match (
            r["credentials"]["ref"].as_str(),
            r["credentials"]["store"].as_str(),
        ) {
            (Some(key), Some(store)) => format!("{key} in {store}"),
            _ => "none is named".to_string(),
        };
        out.insert("key".into(), json!(key));
    }
    if let Some(t) = r["temperature"].as_f64() {
        out.insert("temperature".into(), json!(t.to_string()));
    }
    for (k, at, unit) in [
        ("context_window", &r["context_window"], "tokens"),
        ("max_tokens", &r["max_tokens"], "tokens"),
        ("kv.slots", &r["kv"]["slots"], "at once"),
        ("kv.ttl", &r["kv"]["ttl"], "s"),
        ("connect_timeout", &r["connect_timeout"], "s"),
        ("read_timeout", &r["read_timeout"], "s"),
    ] {
        if let Some(n) = at.as_f64() {
            #[allow(clippy::cast_possible_truncation)]
            out.insert(k.into(), json!(format!("{} {unit}", thousands(n as i64))));
        }
    }
    if let Some(v) = r["kv"]["overflow"].as_str() {
        out.insert("kv.overflow".into(), json!(v));
    }
    out
}

/// What the view of `id` has to say, asked of the agent now.
async fn wanted(rig: &Rig, id: &str, missing: &[&str]) -> Result<Value> {
    let r = rig.cell_call(id, json!({"type": "reflect"})).await?;
    let models: Vec<&String> = r["capabilities"]
        .as_object()
        .ok_or_else(|| format!("{id}: {r}"))?
        .keys()
        .collect();
    Ok(json!({
        "title": r["model"].as_str().unwrap_or("No model of its own"),
        "state": if missing.is_empty() { "Configured" } else { "Not configured" },
        "models": models,
        // with no model it is said once, under what is missing
        "count": (!missing.contains(&"model")).then(|| models.len().to_string()),
        "facts": facts_of(&r, missing),
    }))
}

/// What the view of `id` says; a missing thing by its name alone.
async fn drawn(ui: &Ui<'_>, id: &str) -> Result<Value> {
    let v = ui.facts(id);
    let mut facts = Map::new();
    for k in v.keys("fact").await? {
        let says = v.fact(&k).text().await?.unwrap_or_default();
        let says = if k.starts_with("missing:") {
            json!(!says.is_empty())
        } else {
            json!(says)
        };
        facts.insert(k, says);
    }
    Ok(json!({
        "title": v.title().text().await?,
        "state": v.pill("state").text().await?,
        "models": v.keys("model").await?,
        "count": v.count("models").text().await?,
        "facts": facts,
    }))
}

/// The view of `id` comes to say what the agent answers: both, for the run's record.
async fn agrees(rig: &Rig, ui: &Ui<'_>, id: &str, missing: &[&str]) -> Result<(bool, Value)> {
    let want = wanted(rig, id, missing).await?;
    let ok = ui
        .until(10.0, || async { Ok(drawn(ui, id).await? == want) })
        .await?;
    Ok((ok, json!({"agent": want, "view": drawn(ui, id).await?})))
}

/// Whether the cell of `id` holds its view without a sideways scroll.
async fn fits(ui: &Ui<'_>, id: &str) -> Result<bool> {
    Ok(ui
        .cell(id)
        .overflows()
        .await?
        .is_some_and(|[across, _]| !across))
}

/// The pictures of the `cells` (`(id, name)`) at their size now, in both skins, the pointer away from them.
async fn pictures(
    rig: &Rig,
    pg: &Page,
    ui: &Ui<'_>,
    size: &str,
    cells: &[(&str, &str)],
) -> Result<()> {
    pg.mouse("mouseMoved", 1390.0, 880.0, 0, 0).await?;
    for skin in ["day", "dark"] {
        let r = rig
            .page_call(
                CANVAS,
                "kernel",
                json!({"type": "update_agent", "id": "skin", "skin": skin}),
            )
            .await?;
        if r.get("error").is_some() {
            return Err(format!("skin {skin}: {r}").into());
        }
        ui.expect(&format!("the {skin} skin"), 10.0, || async {
            Ok(ui.skin().await?.as_deref() == Some(skin))
        })
        .await?;
        pg.settled().await?;
        for (id, name) in cells {
            let Rect { x, y, w, h, .. } = ui
                .cell(id)
                .frame()
                .rect()
                .await?
                .ok_or("no cell to picture")?;
            let shot = pg
                .cdp("Page.captureScreenshot", json!({"format": "png", "clip": {"x": x - 12.0, "y": y - 12.0, "width": w + 24.0, "height": h + 24.0, "scale": 2}}))
                .await?;
            std::fs::write(
                rig.art.join(format!("{name}-{size}-{skin}.png")),
                png::base64(shot["data"].as_str().unwrap_or_default())?,
            )?;
        }
    }
    Ok(())
}

/// Cell `id` alone on the page, 900 px wide; whether it holds its view.
async fn enlarge(rig: &Rig, ui: &Ui<'_>, id: &str) -> Result<bool> {
    reset::hide_except(rig, CANVAS, &[id]).await?;
    rig.move_cell(
        CANVAS,
        id,
        &json!({"x": 40, "y": 40, "w": 900, "h": HEIGHT}),
    )
    .await?;
    ui.expect("the large cell", 10.0, || async {
        Ok(ui.cell(id).size().await?.is_some_and(|[w, _]| w > 800.0))
    })
    .await?;
    fits(ui, id).await
}

/// The record of `id` changed by the page's own call.
async fn update(rig: &Rig, id: &str, fields: Value) -> Result<Value> {
    let mut call = json!({"type": "update_agent", "id": id});
    for (k, v) in fields.as_object().into_iter().flatten() {
        call[k] = v.clone();
    }
    let r = rig.page_call(CANVAS, "kernel", call).await?;
    if r.get("error").is_some() {
        return Err(format!("update {id}: {r}").into());
    }
    Ok(r)
}

async fn view(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let mut fit = Vec::new();
    for id in [SERVER, ENGINE, PLAIN] {
        let title = ui.facts(id).title();
        ui.expect(&format!("the view of {id}"), 30.0, || title.present())
            .await?;
        fit.push(json!([id, "small", fits(&ui, id).await?]));
    }
    let (ok, seen) = agrees(rig, &ui, SERVER, &[]).await?;
    r.set(
        "1 a configured provider: its endpoint, models, key and settings are what the agent answers",
        ok && seen["view"]["facts"]["key"] == "door in page_credentials"
            && seen["view"]["models"] == json!(["small-model", "large-model"]),
    );
    info.insert("server".into(), seen);
    let (ok, seen) = agrees(rig, &ui, ENGINE, &["tokenizer", "model"]).await?;
    r.set(
        "2 a local engine that is not configured names what is missing, and no key",
        ok && ui.facts(ENGINE).count("missing").text().await?.as_deref() == Some("2"),
    );
    info.insert("engine".into(), seen);
    let (ok, seen) = agrees(rig, &ui, PLAIN, &[]).await?;
    r.set(
        "3 a provider whose server names the model is configured without one",
        ok && ui.facts(PLAIN).empty().present().await?,
    );
    info.insert("plain".into(), seen);
    let shots = [(SERVER, "provider"), (ENGINE, "unconfigured")];
    pictures(rig, pg, &ui, "small", &shots).await?;

    update(
        rig,
        SERVER,
        json!({"model": "other-model", "endpoint": "http://127.0.0.1:9/other/v1", "temperature": 0.7}),
    )
    .await?;
    let (ok, seen) = agrees(rig, &ui, SERVER, &[]).await?;
    r.set(
        "4 another model, endpoint and temperature in the record show",
        ok && seen["view"]["title"] == "other-model"
            && seen["view"]["facts"]["temperature"] == "0.7",
    );
    info.insert("changed".into(), seen);

    let large = enlarge(rig, &ui, SERVER).await?;
    let (server_ok, _) = agrees(rig, &ui, SERVER, &[]).await?;
    fit.push(json!([SERVER, "large", large]));
    pictures(rig, pg, &ui, "large", &shots[..1]).await?;
    rig.page_call(CANVAS, CANVAS, json!({"type": "show", "id": ENGINE}))
        .await?;
    let title = ui.facts(ENGINE).title();
    ui.expect("the engine's view again", 10.0, || title.present())
        .await?;
    let large = enlarge(rig, &ui, ENGINE).await?;
    let (engine_ok, _) = agrees(rig, &ui, ENGINE, &["tokenizer", "model"]).await?;
    fit.push(json!([ENGINE, "large", large]));
    pictures(rig, pg, &ui, "large", &shots[1..]).await?;

    update(
        rig,
        ENGINE,
        json!({"tokenizer": "/opt/engine/tokenizer.json", "model": "small-model"}),
    )
    .await?;
    let (ok, seen) = agrees(rig, &ui, ENGINE, &[]).await?;
    r.set(
        "5 what was missing is in the record: the view says it is configured",
        ok && seen["view"]["state"] == "Configured",
    );
    info.insert("completed".into(), seen);
    r.set(
        "6 the large cells say the same, and no size scrolls sideways",
        server_ok && engine_ok && fit.iter().all(|f| f[2] == json!(true)),
    );
    info.insert("fits".into(), json!(fit));

    let controls = ui.facts(ENGINE).controls().await?;
    r.set("7 the view has no control", controls == 0);

    let errors = page_errors(&pg.logs());
    r.set("8 the page has no error", errors.is_empty());
    info.insert("console".into(), json!(errors));
    Ok(())
}

async fn play(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    let cells = [
        json!({"id": SERVER, "handler_module": "openai_backend.tools", "endpoint": "http://127.0.0.1:9/v1", "model": "small-model",
            "models": ["small-model", "large-model"], "context_window": 32768, "max_tokens": 4096, "temperature": 0.2,
            "credentials": {"store": "page_credentials", "ref": "door"}, "memory_store_id": "memory", "x": 40}),
        json!({"id": ENGINE, "handler_module": "stdio_backend.tools", "command": ["/opt/engine/bin/run", "--threads", "8"],
            "memory_store_id": "memory", "x": 380}),
        json!({"id": PLAIN, "handler_module": "vllm_backend.tools", "endpoint": "http://127.0.0.1:9/v1", "kv_slots": 4,
            "kv_overflow": "evict", "memory_store_id": "memory", "x": 720}),
    ];
    for mut c in cells {
        c["y"] = json!(40);
        c["w"] = json!(300);
        c["h"] = json!(HEIGHT);
        rig.seed(CANVAS, &c)
            .await
            .map_err(|e| format!("seed {}: {e}", c["id"]))?;
    }
    reset::hide_except(rig, CANVAS, &[SERVER, ENGINE, PLAIN]).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    let res = view(rig, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res = play(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    if let Err(e) = res {
        r.set(&format!("the run ended: {e}"), false);
    }
    Ok(r.finish(&mut rig, info, 6000))
}
