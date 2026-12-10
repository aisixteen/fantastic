//! E62 mcp_server — ONE remote MCP server as a host agent, from the canvas:
//!
//! Why whole product: real clicks on the mcp tile add a server whose key stays in the credentials file, and the tools are read from a live MCP server.
//!
//! a) the double-click's `mcp connector` tile asks for the server (its add form);
//! b) url + key → `add_mcp` (the canvas's `web_call`): an `mcp_client.tools` agent under
//!    `canvas_root`, naming its key's ref — the key itself on no record (it is in
//!    the user's credentials file, bound to the server's host);
//! c) the form gives way to the agent's view: its url, the server, its TOOLS;
//! d) a tool answers through the agent (`fantastic send`), and the server saw the
//!    key as `Authorization: Bearer` on EVERY request;
//! e) ⟳ lists again (`boot`): the server is asked for its tools once more.
//!
//! The server is the lib's fake (`mocks::mcp`, shared with E95: protocol 2026-07-28, it
//! refuses a request without the key).

use fantastic_e2e::mcp::session::result_of;
use fantastic_e2e::mocks::mcp::Fake;
use fantastic_e2e::browser::rig::{keys_dir, private_write, spot, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "mcp_server", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// JS: the first match of a selector in the page or in any frame body's shadow root (a
/// renderer draws there), or `null`.
const DEEP: &str = "(s=>document.querySelector(s)||[...document.querySelectorAll('.agent-frame .frame-body')].map(b=>b.shadowRoot&&b.shadowRoot.querySelector(s)).find(Boolean)||null)";

/// JS: the page's own questions answered — the url, then the key — and each one kept
/// (`window.__asked`): the connector's add form may be the page asking.
fn answer_prompts(url: &str, key: &str) -> Result<String> {
    Ok(format!(
        "(()=>{{window.__asked=[]; const a=[{}, {}]; window.prompt=(q)=>{{window.__asked.push(String(q)); return a.length ? a.shift() : null;}}; return true}})()",
        serde_json::to_string(url)?,
        serde_json::to_string(key)?
    ))
}

async fn drive(rig: &mut Rig, fake: &Fake, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let rp = rig.page(1600, 1000, &[]).await?;
    let pg: &Page = &rp;
    // a) the tile → the form (an add form in a frame, or the page asking for the url and the key)
    pg.js(&answer_prompts(&fake.url(), &fake.key)?).await?;
    spot(pg, 400.0, 300.0, "mcp connector").await?;
    r.insert("form".into(), json!(pg.until(&format!("!!{DEEP}('.mcp-add input[name=url]') || (window.__asked||[]).length > 0"), 10.0).await?));
    info.insert("asked".into(), pg.js("window.__asked || []").await?);
    // b) url + key → add (the canvas's `add_mcp`, through its `web_call`)
    pg.js(&format!(
        "(()=>{{const f={DEEP}('.mcp-add'); if(!f) return false; f.querySelector('input[name=url]').value={}; f.querySelector('input[name=key]').value={}; f.requestSubmit(); return true}})()",
        serde_json::to_string(&fake.url())?,
        serde_json::to_string(&fake.key)?
    ))
    .await?;
    // c) its view: url, server, tools (the agent's renderer)
    r.insert("view".into(), json!(pg.until(&format!("!!{DEEP}('.mcp-view .tool')"), secs).await?));
    info.insert("form_note".into(), pg.js(&format!("{DEEP}('.mcp-add .err')?.textContent || ''")).await?);
    let t = pg.js(&format!("{DEEP}('.mcp-view')?.innerText || ''")).await?;
    let text = t.as_str().unwrap_or("").to_string();
    info.insert("view".into(), json!(text.chars().take(400).collect::<String>()));
    r.insert("view_url".into(), json!(text.contains(&fake.url())));
    r.insert("view_server".into(), json!(text.contains("e2e-fake")));
    r.insert("view_tools".into(), json!(text.contains("get_weather") && !text.contains("reflect —")));
    r.insert("form_gone".into(), json!(!pg.js_true(&format!("!!{DEEP}('.mcp-add')")).await?));
    // e) ⟳ lists again
    let before = fake.calls("tools/list").len();
    pg.js(&format!("{DEEP}('.mcp-view h4 button')?.click()")).await?;
    // the fake's own request arrivals are the event; `secs` is the guard
    fake.calls_beyond("tools/list", before, secs).await;
    r.insert("relisted".into(), json!(fake.calls("tools/list").len() > before));
    rig.close_page(rp).await?;
    Ok(())
}

async fn after(rig: &Rig, fake: &Fake, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let key = fake.key.as_str();
    // b) the agent, its ref, no key on any record
    // the connector agents, under the canvas's node (not the `mcp` leg's own bridge)
    let recs: Vec<std::path::PathBuf> = fantastic_e2e::oslayer::walk(&rig.proj.join(".fantastic").join("agents"))
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "agent.yaml") && p.parent().and_then(|d| d.file_name()).is_some_and(|n| n.to_string_lossy().starts_with("mcp_")))
        .filter(|p| p.to_string_lossy().replace('\\', "/").contains("canvas_root/agents/"))
        .collect();
    info.insert("agents".into(), json!(recs.iter().map(|p| p.strip_prefix(&rig.proj).unwrap_or(p).to_string_lossy().into_owned()).collect::<Vec<_>>()));
    let rec = recs.first().map_or_else(|| json!({}), |p| fantastic_e2e::browser::canvas::yaml_or_empty(p));
    let aid = rec["id"].as_str().unwrap_or("").to_string();
    r.insert("agent_under_canvas".into(), json!(!recs.is_empty()));
    r.insert("agent_names_ref".into(), json!(rec["credentials"]["ref"].as_str().unwrap_or("").starts_with("mcp_client/127.0.0.1:")));
    let leaked: Vec<String> = fantastic_e2e::oslayer::walk(&rig.proj.join(".fantastic"))
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "yaml") && std::fs::read(p).map(|b| String::from_utf8_lossy(&b).contains(key)).unwrap_or(false))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    r.insert("key_on_no_record".into(), json!(leaked.is_empty()));
    let creds = keys_dir(&rig.home).join("page_credentials.yaml");
    r.insert("key_in_home".into(), json!(creds.exists() && std::fs::read_to_string(&creds)?.contains(key)));
    // d) a tool answers through the agent
    let ans = result_of(&rig.proj.join(".fantastic"), &aid, json!({"type": "get_weather", "city": "Kyiv"}), 60.0).await;
    info.insert("answer".into(), json!(ans.to_string().chars().take(300).collect::<String>()));
    r.insert("tool_answers".into(), json!(ans.to_string().contains("sunny in Kyiv")));
    let seen = fake.all();
    r.insert("bearer_every_time".into(), json!(!seen.is_empty() && seen.iter().all(|(h, _)| h["authorization"].as_str() == Some(&format!("Bearer {key}")))));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    // where keys are kept: the user's choice (plain), as a set-up leaves it
    private_write(&keys_dir(&rig.home).join("mode"), "plain")?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompts_answer_the_url_then_the_key() {
        let js = answer_prompts("http://127.0.0.1:9/mcp", "k\"1").unwrap();
        assert!(js.contains(r#"const a=["http://127.0.0.1:9/mcp", "k\"1"];"#), "{js}");
        assert!(DEEP.starts_with("(s=>document.querySelector(s)||"));
    }
}
