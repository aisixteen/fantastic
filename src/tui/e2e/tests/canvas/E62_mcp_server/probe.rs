//! E62 mcp_server — ONE remote MCP server as a host agent, from the canvas:
//!
//! Why whole product: real clicks on the mcp tile add a server, and the tools are read from a live MCP server.
//!
//! a) the double-click's `mcp connector` tile asks for the server (its add form);
//! b) the url → `add_mcp` (the canvas's own verb): an `mcp_client.tools` agent under
//!    `canvas_root`. Its key is records, as a user writes them (#1165): the agent's
//!    `credentials` and its `get` line on the page's key store, the store's file backend
//!    and the ref, and the key file — written with the host stopped;
//! c) the agent's view: its url, the server, its TOOLS;
//! d) a tool answers through the agent (`fantastic send`), and the server saw the
//!    key as `Authorization: Bearer` on EVERY request;
//! e) ⟳ lists again (`boot`): the server is asked for its tools once more.
//!
//! The server is the lib's fake (`mocks::mcp`, shared with E95: protocol 2026-07-28, it
//! refuses a request without the key).

use fantastic_e2e::mcp::session::result_of;
use fantastic_e2e::mocks::mcp::Fake;
use fantastic_e2e::browser::rig::{private_write, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::{Ui, Q};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "mcp_server", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The connector agents under the canvas's node (not the `mcp` leg's own bridge).
fn mcp_records(rig: &Rig) -> Vec<std::path::PathBuf> {
    let agents = rig.proj.join(".fantastic").join("agents");
    fantastic_e2e::oslayer::walk(&agents)
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "agent.yaml") && p.parent().and_then(|d| d.file_name()).is_some_and(|n| n.to_string_lossy().starts_with("mcp_")))
        .filter(|p| p.to_string_lossy().replace('\\', "/").contains("canvas_root/agents/"))
        .collect()
}

async fn add(rig: &mut Rig, fake: &Fake, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1600, 1000, &[]).await?;
    let pg: &Page = &rp;
    // a) the tile → the form (an add form in a frame, or the page asking for the url)
    let ui = Ui::new(pg);
    ui.answer_prompts(&[&fake.url()]).await?;
    ui.popup().spot(400.0, 300.0, "mcp connector").await?;
    let (add, url_in) = (ui.at(&[Q::part("mcp-add")]), ui.at(&[Q::part("mcp-add"), Q::part("mcp-url")]));
    r.insert("form".into(), json!(pg.until_fn(10.0, || async { Ok(url_in.present().await? || !ui.prompts_asked().await?.is_empty()) }).await?));
    info.insert("asked".into(), json!(ui.prompts_asked().await?));
    // b) the url → add (the canvas's `add_mcp`, called as the page calls it)
    if add.present().await? {
        url_in.type_text(&fake.url()).await?;
        add.eval("(f) => (f.requestSubmit(), true)").await?;
    }
    // the agent's record reaches disk when the store flushes: its own file event ends the wait (#131)
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let flushed = || mcp_records(rig).first().is_some_and(|p| fantastic_e2e::browser::canvas::yaml_or_empty(p)["id"].is_string());
    info.insert("record_flushed".into(), json!(fantastic_e2e::fswatch::until(&rig.proj.join(".fantastic"), flushed, secs).await));
    rig.close_page(rp).await?;
    Ok(())
}

/// The key as records, the host stopped: the agent names the ref in the page's key store and
/// holds its `get` there; the store's record names its file and declares the ref for the
/// server's host; the key file holds the value. Answers how many requests the server saw
/// before (the agent's first connect, with no key yet).
async fn seed_key(rig: &mut Rig, fake: &Fake) -> Result<usize> {
    let rec = mcp_records(rig).first().cloned().ok_or("add_mcp made no agent under the canvas")?;
    let aid = fantastic_e2e::browser::canvas::yaml_or_empty(&rec)["id"].as_str().unwrap_or("").to_string();
    let host = fantastic_e2e::browser::rig::host_of(&fake.url());
    let r = format!("mcp_client/{host}");
    let file = std::path::absolute(rig.home.join("keys").join("page_credentials.yaml"))?;
    rig.stop().await;
    let before = fake.all().len();
    rig.patch_host_agent(&aid, &json!({"credentials": {"store": "page_credentials", "ref": r}, "can": {"page_credentials": {"call": ["get"]}}}))?;
    rig.patch_host_agent("page_credentials", &json!({"backend": "file", "file": file.to_string_lossy(), "refs": {r.clone(): {"host": host, "fields": ["api_key"]}}}))?;
    private_write(&file, &serde_yaml::to_string(&json!({"refs": {r: {"host": host, "fields": {"api_key": fake.key}}}}))?)?;
    rig.start().await?;
    Ok(before)
}

async fn drive(rig: &mut Rig, fake: &Fake, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    add(rig, fake, r, info).await?;
    let before = seed_key(rig, fake).await?;
    info.insert("requests_before_key".into(), json!(before));
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let rp = rig.page(1600, 1000, &[]).await?;
    let pg: &Page = &rp;
    let ui = Ui::new(pg);
    let add = ui.at(&[Q::part("mcp-add")]);
    // c) its view: url, server, tools (the agent's renderer)
    let view = ui.at(&[Q::part("mcp-view")]);
    let tool = ui.at(&[Q::part("mcp-view"), Q::part("mcp-tool")]);
    r.insert("view".into(), json!(ui.until(secs, || async { tool.present().await }).await?));
    info.insert("form_note".into(), json!(ui.at(&[Q::part("mcp-add"), Q::part("mcp-note")]).text().await?.unwrap_or_default()));
    let text = view.text().await?.unwrap_or_default();
    info.insert("view".into(), json!(text.chars().take(400).collect::<String>()));
    r.insert("view_url".into(), json!(text.contains(&fake.url())));
    r.insert("view_server".into(), json!(text.contains("e2e-fake")));
    r.insert("view_tools".into(), json!(text.contains("get_weather") && !text.contains("reflect —")));
    r.insert("form_gone".into(), json!(!add.present().await?));
    // e) ⟳ lists again
    let before = fake.calls("tools/list").len();
    ui.at(&[Q::part("mcp-view"), Q::part("mcp-relist")]).click().await?;
    // the fake's own request arrivals are the event; `secs` is the guard
    fake.calls_beyond("tools/list", before, secs).await;
    r.insert("relisted".into(), json!(fake.calls("tools/list").len() > before));
    rig.close_page(rp).await?;
    Ok(())
}

async fn after(rig: &Rig, fake: &Fake, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let key = fake.key.as_str();
    // b) the agent, under the canvas
    let recs = mcp_records(rig);
    info.insert("agents".into(), json!(recs.iter().map(|p| p.strip_prefix(&rig.proj).unwrap_or(p).to_string_lossy().into_owned()).collect::<Vec<_>>()));
    let rec = recs.first().map_or_else(|| json!({}), |p| fantastic_e2e::browser::canvas::yaml_or_empty(p));
    let aid = rec["id"].as_str().unwrap_or("").to_string();
    r.insert("agent_under_canvas".into(), json!(!recs.is_empty()));
    // d) a tool answers through the agent
    let ans = result_of(&rig.proj.join(".fantastic"), &aid, json!({"type": "get_weather", "city": "Kyiv"}), 60.0).await;
    info.insert("answer".into(), json!(ans.to_string().chars().take(300).collect::<String>()));
    r.insert("tool_answers".into(), json!(ans.to_string().contains("sunny in Kyiv")));
    // every request once its key is in the records
    let before = usize::try_from(info["requests_before_key"].as_u64().unwrap_or(0)).unwrap_or(0);
    let seen: Vec<_> = fake.all().into_iter().skip(before).collect();
    r.insert("bearer_every_time".into(), json!(!seen.is_empty() && seen.iter().all(|(h, _)| h["authorization"].as_str() == Some(&format!("Bearer {key}")))));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home()?;
    let key = fantastic_e2e::ws::token("mcp-e2e");
    let fake = Fake::start(&key).await?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let mut res = drive(&mut rig, &fake, &mut r, &mut info).await;
    if res.is_ok() {
        res = after(&rig, &fake, &mut r, &mut info).await;
    }
    rig.stop().await;
    fake.server.stop();
    res?;
    let ok = r.values().all(truthy);
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info));
    let note = if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) };
    Ok(rig.finish(ok, &note))
}
