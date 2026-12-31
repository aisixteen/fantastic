//! E369 setup_chat — A CHAT SETS ITSELF UP, in its own conversation: see README.
//!
//! Why whole product: the shipped tree's own grants, the setup script, the kernel's `create_agent`, the page's chat view
//! and a provider's request to a server meet only here.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::{Page, Rect};
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub const PROBE: Probe = Probe {
    id: "setup_chat",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
const LEAD: &str = "lead";
/// The provider its setup makes.
const PROVIDER: &str = "lead_provider";
/// The model the stub serves and lists.
const MODEL: &str = "stub-model";
/// The MCP agent of a setup, there while the person asks for it.
const MCP: &str = "setup_mcp";
const ANSWER: &str = "The lead speaks.";
/// The key the person saves, and the store they pick for it. It keeps its keys in a file here:
/// no test uses the keychain of the computer it runs on.
const KEY: &str = "e2e-key-of-the-stub";
const PICKED: &str = "keychain_credentials";

/// The chat's open question: its text and its buttons (without the one of its own field).
async fn open(ui: &Ui<'_>) -> Result<Option<(String, Vec<String>)>> {
    let rows = ui.chat_of(LEAD).rows().await?;
    let all = rows["inquiries"].as_array().cloned().unwrap_or_default();
    Ok(all.iter().rev().find(|q| q["answered"] == json!(false)).map(|q| {
        let options = q["options"].as_array().into_iter().flatten();
        (
            q["q"].as_str().unwrap_or_default().to_string(),
            options.filter_map(Value::as_str).map(str::to_string).collect(),
        )
    }))
}

/// Wait for the question that begins with `text`; its buttons.
async fn asked(ui: &Ui<'_>, text: &str) -> Result<Vec<String>> {
    let step = format!("the question `{text}`");
    ui.expect(&step, 30.0, || async { Ok(open(ui).await?.is_some_and(|(q, _)| q.starts_with(text))) })
        .await?;
    // the words that come with it stand above it and move it down: a press waits until it is at rest
    ui.page().settled().await?;
    Ok(open(ui).await?.map(|(_, o)| o).unwrap_or_default())
}

/// Wait for a message of the chat that holds `text`.
async fn said(ui: &Ui<'_>, text: &str) -> Result<()> {
    ui.expect(&format!("the words `{text}`"), 30.0, || heard(ui, text)).await
}

/// Whether a message of the chat holds `text`.
async fn heard(ui: &Ui<'_>, text: &str) -> Result<bool> {
    let rows = ui.chat_of(LEAD).rows().await?;
    let all = rows["agent"].as_array().cloned().unwrap_or_default();
    Ok(all.iter().filter_map(Value::as_str).any(|m| m.contains(text)))
}

/// The chat's cell as it is now, in both skins.
async fn picture(rig: &Rig, pg: &Page, ui: &Ui<'_>, name: &str) -> Result<()> {
    pg.mouse("mouseMoved", 1390.0, 880.0, 0, 0).await?;
    for skin in ["day", "dark"] {
        let set = json!({"type": "update_agent", "id": "skin", "skin": skin});
        let r = rig.page_call(CANVAS, "kernel", set).await?;
        if r.get("error").is_some() {
            return Err(format!("skin {skin}: {r}").into());
        }
        ui.expect(&format!("the {skin} skin"), 10.0, || async { Ok(ui.skin().await?.as_deref() == Some(skin)) })
            .await?;
        pg.settled().await?;
        let Rect { x, y, w, h, .. } = ui.cell(LEAD).frame().rect().await?.ok_or("no cell to picture")?;
        let clip = json!({"x": x - 12.0, "y": y - 12.0, "width": w + 24.0, "height": h + 24.0, "scale": 2});
        let shot = pg.cdp("Page.captureScreenshot", json!({"format": "png", "clip": clip})).await?;
        std::fs::write(rig.art.join(format!("{name}-{skin}.png")), png::base64(shot["data"].as_str().unwrap_or_default())?)?;
    }
    Ok(())
}

/// The ids of the tree's agents, sorted.
fn agents(rig: &Rig) -> Vec<String> {
    let mut ids = rig.host_ids();
    ids.sort();
    ids
}

async fn first_time(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(LEAD);
    let who = asked(&ui, "This chat has no AI yet").await?;
    said(&ui, "Nothing is made before you press").await?;
    r.set(
        "1 `lead` speaks first: it has no AI yet, and who sets it up",
        ["My AI agent does it", "Expose MCP", "I do it here"].iter().all(|w| who.iter().any(|o| o == w)) && !agents(rig).iter().any(|a| a == PROVIDER),
    );
    picture(rig, pg, &ui, "1-first").await?;

    chat.say("hello?").await?;
    said(&ui, "The question below takes the answer").await?;
    r.set("2 a message in the chat's input changes nothing", open(&ui).await?.is_some_and(|(_, o)| o == who));

    let up = || agents(rig).iter().any(|a| a == MCP);
    let before = up();
    chat.choose("Expose MCP").await?;
    let on = asked(&ui, "An MCP server for this setup is on").await?;
    said(&ui, "mcp --statedir").await?;
    let made = ui.until(10.0, || async { Ok(up()) }).await?;
    picture(rig, pg, &ui, "1-mcp").await?;
    chat.choose("I do it here").await?;
    let kinds = asked(&ui, "Which provider?").await?;
    let gone = ui.until(10.0, || async { Ok(!up()) }).await?;
    r.set(
        "2a Expose MCP puts one MCP agent up and shows its command; I do it here takes it away",
        !before && made && gone && on == ["Check", "I do it here"],
    );
    picture(rig, pg, &ui, "2-provider").await?;
    chat.choose("OpenAI-compatible server").await?;
    asked(&ui, "What is the address").await?;
    chat.answer_own(&stub.url()).await?;
    let keyed = asked(&ui, "Does the server need a key?").await?;
    r.set(
        "3 provider, address and key are asked one after the other",
        ["Anthropic", "OpenAI", "Ollama", "vLLM"].iter().all(|k| kinds.iter().any(|o| o == k)) && keyed.iter().any(|o| o == "No key"),
    );
    info.insert("providers".into(), json!(kinds));
    chat.choose("No key").await?;

    asked(&ui, "Which model?").await?;
    chat.choose("Show its models").await?;
    ui.expect("the server's models", 30.0, || async { Ok(open(&ui).await?.is_some_and(|(_, o)| o.iter().any(|m| m == MODEL))) })
        .await?;
    let bare = rig.host_record(LEAD).unwrap_or_default();
    r.set("4 the models are the server's own, and `lead` runs on none yet", !bare.is_null() && bare.get("provider_id").is_none());
    picture(rig, pg, &ui, "3-models").await?;
    chat.choose(MODEL).await?;
    asked(&ui, "Settings?").await?;
    chat.choose("Keep as they are").await?;

    asked(&ui, "lead: provider OpenAI-compatible server").await?;
    let summary = open(&ui).await?.map(|(q, _)| q).unwrap_or_default();
    picture(rig, pg, &ui, "4-summary").await?;
    let asked_before = stub.pass_count();
    chat.choose("Apply").await?;
    said(&ui, "Done: ").await?;
    // its record is on disk a moment later
    let wired = || async { Ok(rig.host_record(LEAD).is_some_and(|on| on["provider_id"] == PROVIDER && on["model"] == MODEL)) };
    let wired = ui.until(10.0, wired).await?;
    r.set(
        "5 Apply makes the provider, the model answers one request, and `lead` runs on it",
        summary.contains(&stub.url())
            && summary.contains(MODEL)
            && asked_before == 0
            && stub.pass_count() == 1
            && wired,
    );
    info.insert("summary".into(), json!(summary));
    pg.settled().await?;
    picture(rig, pg, &ui, "5-done").await?;

    // the same chat goes on, with the model
    chat.say("who are you?").await?;
    let spoke = ui.until(30.0, || async { heard(&ui, ANSWER).await }).await?;
    let about = chat.about().await?;
    r.set("6 the same chat answers with the model that was picked", spoke && about["model"] == MODEL && about["backend"] == "openai");
    info.insert("lead".into(), json!({"about": about, "rows": chat.rows().await?}));
    picture(rig, pg, &ui, "6-answers").await?;
    Ok(())
}

async fn again(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(LEAD);
    let ids = agents(rig);
    let before = rig.host_record(PROVIDER).unwrap_or_default();
    // by mistake: `/setup` in the chat's own input says that it is set up, and goes back
    chat.say("/setup").await?;
    let by_word = asked(&ui, "lead is already set up").await?;
    picture(rig, pg, &ui, "7-back").await?;
    chat.choose("Go back").await?;
    said(&ui, "Nothing changed.").await?;
    // and the button, once the chat rests: its last words show a moment before the setup ends, and a
    // press in that moment finds it still running
    ui.expect("the chat at rest", 30.0, || async { Ok(chat.part("state")?.attr("data-state").await?.as_deref() == Some("done")) }).await?;
    chat.part("setup")?.click().await?;
    ui.expect("the setup's question again", 30.0, || async { Ok(open(&ui).await?.is_some()) }).await?;
    let parts = asked(&ui, "lead is already set up: it uses OpenAI-compatible server, model stub-model").await?;
    r.set(
        "7 `/setup` and the button say that it is set up and offer the way back or a change",
        by_word == parts && parts.first().is_some_and(|p| p == "Go back") && ["Model", "Key", "Address", "Settings", "Other provider", "Test", "Go back"].iter().all(|p| parts.iter().any(|o| o == p)),
    );
    chat.choose("Settings").await?;
    asked(&ui, "Settings?").await?;
    chat.choose("Temperature").await?;
    asked(&ui, "Temperature?").await?;
    chat.answer_own("0.5").await?;
    asked(&ui, "Settings?").await?;
    chat.choose("Keep as they are").await?;
    asked(&ui, "lead: provider").await?;
    let passes = stub.pass_count();
    chat.choose("Apply").await?;
    ui.expect("the second Done", 30.0, || async {
        let rows = chat.rows().await?;
        let all = rows["agent"].as_array().cloned().unwrap_or_default();
        Ok(all.iter().filter_map(Value::as_str).filter(|m| m.contains("Done: ")).count() == 2)
    })
    .await?;
    let mut want = before.clone();
    want["temperature"] = json!(0.5);
    ui.until(10.0, || async { Ok(rig.host_record(PROVIDER).is_some_and(|r| r == want)) }).await?;
    let after = rig.host_record(PROVIDER).unwrap_or_default();
    let sent = stub.passes().last().and_then(|p| p.body.clone()).unwrap_or_default();
    r.set(
        "8 one setting changes alone: the record, and the next request",
        after == want && sent["temperature"] == json!(0.5) && stub.pass_count() == passes + 1 && agents(rig) == ids,
    );
    info.insert("record".into(), json!({"before": before, "after": after}));
    picture(rig, pg, &ui, "8-changed").await?;

    let seen = chat.rows().await?;
    pg.open(&rig.url_of(CANVAS)).await?;
    ui.expect("the chat after a reload", 30.0, || chat.drawn()).await?;
    let same = ui
        .until(20.0, || async {
            let now = chat.rows().await?;
            Ok(now["agent"].as_array().and_then(|a| a.last().cloned()) == seen["agent"].as_array().and_then(|a| a.last().cloned()))
        })
        .await?;
    r.set("9 after a reload the chat stands as it was", same);
    let errors = page_errors(&pg.logs());
    r.set("10 the page has no error", errors.is_empty());
    info.insert("console".into(), json!(errors));
    Ok(())
}

/// The command the chat shows, run by a shell as the person's terminal runs it; the key is typed.
async fn save_the_key(rig: &Rig, ui: &Ui<'_>) -> Result<()> {
    said(ui, "read -rs FANTASTIC_KEY").await?;
    let rows = ui.chat_of(LEAD).rows().await?;
    let all = rows["agent"].as_array().cloned().unwrap_or_default();
    let texts = all.iter().rev().filter_map(Value::as_str);
    let command = texts.flat_map(str::lines).find_map(|l| Some(l[l.find("read -rs")?..].to_string()));
    let command = command.ok_or("the chat shows no command")?;
    let programs = rig.binary.parent().ok_or("the program has no folder")?;
    let mut shell = tokio::process::Command::new("bash");
    shell.args(["-c", &command]).current_dir(&rig.proj).env("FANTASTIC_HOME", &rig.home);
    shell.env("PATH", format!("{}:/usr/bin:/bin", programs.display()));
    let mut shell = shell.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn()?;
    let mut typed = shell.stdin.take().ok_or("no stdin")?;
    typed.write_all(format!("{KEY}\n").as_bytes()).await?;
    drop(typed);
    let out = tokio::time::timeout(Duration::from_secs(30), shell.wait_with_output()).await??;
    if !out.status.success() {
        return Err(format!("`{command}` failed: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

async fn with_a_key(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(LEAD);
    chat.say("/setup").await?;
    asked(&ui, "lead is already set up").await?;
    chat.choose("Key").await?;
    asked(&ui, "Does the server need a key?").await?;
    chat.choose("It needs a key").await?;
    let places = asked(&ui, "Where is the key to be kept?").await?;
    picture(rig, pg, &ui, "9-place").await?;
    chat.choose(&format!("In a file ({PICKED})")).await?;
    asked(&ui, "Save the key from your terminal").await?;
    save_the_key(rig, &ui).await?;
    picture(rig, pg, &ui, "10-key").await?;
    chat.choose("Key is saved").await?;
    let sum = asked(&ui, "lead: provider").await?;
    let summary = open(&ui).await?.map(|(q, _)| q).unwrap_or_default();
    chat.choose("Apply").await?;
    let sent = ui.until(30.0, || async { Ok(stub.keys().last() == Some(&Some(KEY.to_string()))) }).await?;
    let kept = |store: &str| {
        let file = rig.home.join("user").join("credentials").join(format!("{store}.yaml"));
        std::fs::read_to_string(file).is_ok_and(|t| t.contains(KEY))
    };
    r.set(
        "11 a key is kept in the place that was picked, and nowhere else; the server gets it",
        places == ["In a file (cli_credentials)".to_string(), format!("In a file ({PICKED})")]
            && sum.iter().any(|o| o == "Apply")
            && summary.contains(&format!("key saved in {PICKED}"))
            && sent
            && kept(PICKED)
            && !kept("cli_credentials")
            && !heard(&ui, KEY).await?,
    );
    info.insert("key".into(), json!({"places": places, "summary": summary, "sent": sent}));
    Ok(())
}

async fn play(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    rig.stop().await;
    rig.patch_host_agent(PICKED, &json!({"backend": "file"}))?;
    rig.start().await?;
    reset::hide_except(rig, CANVAS, &[LEAD]).await?;
    rig.move_cell(CANVAS, LEAD, &json!({"x": 40, "y": 40, "w": 560, "h": 780})).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    let res = async {
        first_time(rig, stub, &rp, r, info).await?;
        again(rig, stub, &rp, r, info).await?;
        with_a_key(rig, stub, &rp, r, info).await
    }
    .await;
    if res.is_err() {
        let ui = Ui::new(&rp);
        info.insert("rows at the end".into(), ui.chat_of(LEAD).rows().await.unwrap_or_default());
        let _ = picture(rig, &rp, &ui, "failed").await;
    }
    reset::clear_page(rig, rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let stub = Mock::vllm(MODEL).await?;
    stub.set_script(|req| {
        let lead = newest_message(req).contains("who are you?");
        (if lead { ANSWER } else { "ready" }.to_string(), Plan::default())
    });
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res = play(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    if let Err(e) = res {
        r.set(&format!("the run ended: {e}"), false);
    }
    Ok(r.finish(&mut rig, info, 6000))
}
