//! kernel/setup_mcp — a chat set up by the person's AI agent over MCP (#1479). NO MODEL: see README.
//!
//! Why whole product: the shipped tree's own grants, the setup script, the kernel's channel and
//! the `fantastic mcp` process between it and the client meet only here.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::lines::is_not_allowed;
use fantastic_e2e::mcp::client::Client;
use fantastic_e2e::mcp::{disk, settled_reply, tool_body};
use fantastic_e2e::mocks::{Mock, Plan};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "setup_mcp",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const LEAD: &str = "lead";
const PROVIDER: &str = "lead_provider";
const SETUP: &str = "setup";
/// The MCP agent of the setup.
const MCP: &str = "setup_mcp";
const MODEL: &str = "stub-model";
/// The key the stub wants: no real one.
const KEY: &str = "e371-no-key";
/// The failure guard of one wait.
const BOUND: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_millis(100);

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home()?;
    let stub = Mock::vllm(MODEL).await?;
    stub.require_key(Some(KEY));
    stub.set_script(|_| ("ready".to_string(), Plan::default()));
    let mut c = Checks::new();
    let out = steps(&mut rig, &stub, &mut c).await;
    rig.stop().await;
    stub.stop();
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// An AI agent's session: `fantastic mcp <args>` in the project; what it is told on connecting.
async fn connect(rig: &Rig, args: &[String]) -> Result<(Client, String)> {
    let mut client = Client::spawn(&rig.binary, args, &rig.proj, &rig.home)?;
    let hello = json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "e371", "version": "1"}});
    let hi = client.call("initialize", Some(hello)).await?;
    client.notify("notifications/initialized", None).await?;
    let told = hi["result"]["instructions"].as_str().unwrap_or_default();
    Ok((client, told.to_string()))
}

/// The client's `send` of one item: the call's own result.
async fn ask(client: &mut Client, item: Value) -> Result<Value> {
    let args = json!({"name": "send", "arguments": {"items": [item]}});
    let reply = client.call("tools/call", Some(args)).await?;
    let (reply, bad) = settled_reply(client, "send", reply).await?;
    let (text, body, _) = tool_body(&reply);
    match body.filter(|_| bad.is_empty()) {
        Some(rows) => Ok(rows[0]["result"].clone()),
        None => Err(format!("the MCP call has no outcome: {text} {bad:?}").into()),
    }
}

/// The chat's newest open question that holds `text`, once it asks it: its number and options.
async fn question(rig: &Rig, text: &str) -> Result<(Value, Vec<String>)> {
    let found = poll(BOUND, EVERY, || async {
        let r = rig.cell_call(LEAD, json!({"type": "inquiries"})).await?;
        let open = r["inquiries"].as_array().cloned().unwrap_or_default();
        let last = open.last().cloned().unwrap_or(Value::Null);
        let it = last["text"].as_str().is_some_and(|t| t.contains(text));
        Ok(it.then_some(last))
    })
    .await?;
    let q = found.ok_or_else(|| format!("the chat never asked {text:?}"))?;
    let options = q["options"].as_array().into_iter().flatten();
    let options = options.filter_map(|o| Some(o.as_str()?.to_string()));
    Ok((q["re"].clone(), options.collect()))
}

/// The person presses `button` of the question that holds `text`.
async fn press(rig: &Rig, text: &str, button: &str) -> Result<Vec<String>> {
    let (re, options) = question(rig, text).await?;
    let say = json!({"type": "send", "text": button, "client_id": "page", "re": re});
    rig.cell_call(LEAD, say).await?;
    Ok(options)
}

/// The MCP agent the setup's record names, and whether an agent of its id is there.
fn exposed(rig: &Rig) -> Result<(Value, bool)> {
    let record = rig.state().join("agents").join(SETUP).join("agent.yaml");
    let named = disk::read_yaml(&record)?["mcp_setup_id"].clone();
    Ok((named, rig.host_ids().iter().any(|id| id == MCP)))
}

async fn until_exposed(rig: &Rig, want: (Value, bool)) -> Result<bool> {
    let met = poll(BOUND, EVERY, || async {
        Ok((exposed(rig)? == want).then_some(()))
    });
    Ok(met.await?.is_some())
}

/// The line of `told` that makes the provider, filled in as an AI agent does.
fn the_line(told: &str, address: &str) -> Result<Value> {
    let line = told
        .lines()
        .find(|l| l.starts_with("{\"target\""))
        .ok_or_else(|| format!("the instructions give no line: {told}"))?;
    let filled = [
        ("<chat>", LEAD),
        ("<bundle>", "openai_backend"),
        ("<address>", address),
        ("<model>", MODEL),
    ]
    .iter()
    .fold(line.to_string(), |l, (hole, with)| l.replace(hole, with));
    Ok(serde_json::from_str(&filled)?)
}

async fn steps(rig: &mut Rig, stub: &Mock, c: &mut Checks) -> Result<()> {
    rig.start().await?;
    let rig: &Rig = rig;

    // 1 · off by default
    let (mut early, everyday) = connect(rig, &[]).await?;
    c.need(
        exposed(rig)? == (Value::Null, false) && !everyday.contains("create_agent"),
        "no MCP agent of the setup is there before the person asks for one",
    );

    // 2 · the person picks it
    let options = press(rig, "This chat has no AI yet", "Expose MCP").await?;
    c.need(
        options == ["My AI agent does it", "Expose MCP", "I do it here"],
        format!("who does it: {options:?}"),
    );
    let (_, options) = question(rig, "An MCP server for this setup is on").await?;
    c.need(
        options == ["Check", "I do it here"] && until_exposed(rig, (json!(MCP), true)).await?,
        format!("one MCP agent is there, named by the setup: {options:?}"),
    );
    let state = rig.state().to_string_lossy().into_owned();
    let command = format!("'{}' mcp --statedir '{state}'", rig.binary.display());
    let shown = disk::rows_text(&rig.state())?.contains(&command);
    c.need(shown, format!("the chat shows the command: {command}"));

    // 3 · the person's AI agent, started with that command
    let args = ["--statedir".to_string(), state];
    let (mut mine, told) = connect(rig, &args).await?;
    c.need(
        told != everyday && told.contains(LEAD) && told.contains("(setup_backend)"),
        format!(
            "it is told how to set `lead` up: {}",
            short(&json!(told), 300)
        ),
    );
    let made = ask(&mut mine, the_line(&told, &stub.url())?).await?;
    // the record is on the disk a moment after the answer
    let there = poll(BOUND, EVERY, || async {
        let there = rig.host_ids().iter().any(|id| id == PROVIDER);
        Ok(there.then_some(()))
    })
    .await?;
    c.need(
        made.get("error").is_none() && there.is_some(),
        format!(
            "the line it was given makes the provider: {}",
            short(&made, 300)
        ),
    );
    let another = json!({"type": "create_agent", "parent_id": SETUP, "id": "more", "handler_module": "web_mcp.tools"});
    let theirs = json!({"type": "update_agent", "id": LEAD, "model": "x"});
    for (target, payload, verb) in [
        ("cli_credentials", save("mine"), "set"),
        ("kernel", theirs, "update_agent"),
        ("kernel", another, "create_agent"),
    ] {
        let got = ask(&mut mine, json!({"target": target, "payload": payload})).await?;
        c.need(
            is_not_allowed(&got, verb) || got["reason"] == "not_allowed",
            format!("nothing else: {verb} on {target}: {}", short(&got, 200)),
        );
    }

    // 4 · the person checks it: the server wants a key, which the person saves with the command
    // the chat shows; the test that failed was no end of the setup
    press(rig, "An MCP server for this setup is on", "Check").await?;
    press(rig, "does not work yet", "Key").await?;
    press(rig, "need a key", "It needs a key").await?;
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        // never the keychain of the computer the test runs on
        let file = "In a file (cli_credentials)";
        press(rig, "Where is the key to be kept?", file).await?;
    }
    question(rig, "Save the key from your terminal").await?;
    c.need(
        exposed(rig)? == (json!(MCP), true),
        "a failed test keeps the MCP agent",
    );
    save_the_key(rig, &args, c).await?;
    press(rig, "Save the key from your terminal", "Key is saved").await?;
    press(rig, "key saved in cli_credentials", "Apply").await?;
    let done = poll(BOUND, EVERY, || async {
        Ok(disk::rows_text(&rig.state())?
            .contains("Done: `lead` runs on")
            .then_some(()))
    })
    .await?;
    c.need(
        done.is_some() && stub.keys().last() == Some(&Some(KEY.to_string())),
        format!("the chat runs on it, with that key: {:?}", stub.keys()),
    );
    c.need(
        until_exposed(rig, (Value::Null, false)).await?,
        "the MCP agent is gone and the setup names none",
    );
    c.need(mine.ended(BOUND).await, "its client is disconnected");
    let code = mine.close(BOUND).await;
    c.need(code == 0, format!("and its process ends well: {code}"));

    // 5 · the everyday one answers on
    let (mut late, told) = connect(rig, &args).await?;
    c.need(told == everyday, "a new client is the everyday agent's");
    for (who, client) in [("an earlier", &mut early), ("a new", &mut late)] {
        let tools = client.call("tools/list", None).await?;
        let any = tools["result"]["tools"].as_array().map_or(0, Vec::len) > 0;
        c.need(any, format!("{who} client is answered after it"));
        client.close(BOUND).await;
    }
    Ok(())
}

/// The call that saves the key under `entry`; the shell's own variable holds it.
fn save(entry: &str) -> Value {
    json!({"type": "set", "ref": entry, "fields": {"api_key": "$env:FANTASTIC_KEY"}})
}

/// The command the chat shows: `fantastic send` has the everyday agent while the setup's is there,
/// which may save a key.
async fn save_the_key(rig: &Rig, state: &[String], c: &mut Checks) -> Result<()> {
    let rows = disk::rows_text(&rig.state())?;
    // the entry the command names: it carries the start of the project's own id
    let at = rows.rfind("lead_key_").ok_or("the chat shows no entry")?;
    let entry: String = rows[at..].chars().take("lead_key_".len() + 8).collect();
    let item = json!({"target": "cli_credentials", "payload": save(&entry)});
    let out = tokio::process::Command::new(&rig.binary)
        .arg("send")
        .args(state)
        .arg(item.to_string())
        .current_dir(&rig.proj)
        .env("FANTASTIC_HOME", &rig.home)
        .env("FANTASTIC_KEY", KEY)
        .output();
    let out = tokio::time::timeout(BOUND, out).await??;
    let (said, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    c.need(
        out.status.success(),
        format!("`fantastic send` is taken: {said} {err}"),
    );
    Ok(())
}
