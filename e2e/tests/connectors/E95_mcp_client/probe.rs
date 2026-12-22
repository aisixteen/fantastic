//! connectors/mcp_client — a remote MCP server as an agent, end to end. NO MODEL.
//!
//! Why whole product: a fake MCP server speaks the Streamable HTTP protocol over a real socket and the packaged host's `mcp_client` agent connects, pages the tool list and calls a tool.
//!
//! A scripted fake MCP server (protocol 2026-07-28, Streamable HTTP — it enforces what
//! the spec makes a server enforce: headers mirror the body, `_meta` on every request,
//! the Bearer key) and the kernel's own `mcp_client` agent, on the PACKAGED host of
//! `RUNTIME` (rust), every call through `web_rest`:
//!
//!   1. boot: `server/discover`, then `tools/list` page by page (by cursor) → the
//!      agent's verbs; tools it cannot serve are skipped and named;
//!   2. `reflect mcp part=docs` is the agent's OWN table, built from each tool's schema;
//!   3. a tool call: arguments → `tools/call`, `Mcp-Name`, `Mcp-Param-Region`;
//!   4. every result mapping: text, `isError` → error, `structuredContent` →
//!      `structured`, image base64 → raw bytes (one body per reply, a later one
//!      `omitted`), an SSE answer (with notifications) settles, `input_required`,
//!      an unknown `resultType`, an SSE stream with no response, the server's
//!      -32602 → bad_arg, an unknown tool → unhandled;
//!   5. THE KEY: an env-backed credential ref (the key in a variable the STORE
//!      reads, never on a record) → `Authorization: Bearer <key>` on EVERY request;
//!      the key never in the ledger nor in any file of the state folder; a record
//!      without `credentials` sends none and the server's 401 is `unauthorized`;
//!   6. LINES: `mcp` holds `creds: get` in its own `can`; an agent holding no line
//!      gets the unknown answer from `creds` and from `mcp`.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::is_unknown_to_agent;
use fantastic_e2e::mocks::mcp::{hdr, Fake, PNG, PROTOCOL};
use fantastic_e2e::fixtures::{get, token_hex};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{or_empty, short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "mcp_client", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const KEY_VAR: &str = "E2E_MCP_KEY";
/// A `user_probe` under `rest` holding no line: what it relays is gated as itself.
const STRANGER: &str = "stranger";
const SERVED: [&str; 8] = ["get_weather", "fail", "picture", "stream", "structured", "ask", "weird", "cut"];

// ─── the run ──────────────────────────────────────────────────────────

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let key = format!("mcp-e2e-{}", token_hex(12));
    // the kernel's STORE reads it (env backend), never a record: handed to the kernel, not set here
    spec.env.push((KEY_VAR.to_string(), key.clone()));
    let fake = Fake::start(&key).await?;
    let work = oslayer::mkdtemp("e2e-mcp-client-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&mut hk, &fake, &work, &mut c).await;
    hk.close().await;
    fake.server.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// `src` sends `payload` to `target` AS ITSELF; the onward result.
async fn via(hk: &HostKernel, src: &str, target: &str, payload: Value) -> Result<Value> {
    let r = hk.send(src, json!({"type": "send", "target": target, "payload": payload})).await?;
    if r.get("sent").is_none() {
        return Ok(json!({"error": format!("relay {src} refused: {}", short(&r, 200)), "relay": true}));
    }
    Ok(or_empty(&r["result"]))
}

async fn steps(hk: &mut HostKernel, fake: &Fake, work: &std::path::Path, c: &mut Checks) -> Result<()> {
    let key = fake.key.clone();
    let root = hk.root_id.clone();
    // the ref: the key's variable, pinned to the fake's host:port
    let r = hk
        .send(&root, json!({"type": "update_agent", "id": "creds",
                            "refs": {"mcp": {"host": format!("127.0.0.1:{}", fake.server.port), "env": {"api_key": KEY_VAR}}}}))
        .await?;
    c.need(r["updated"] == true, format!("the mcp ref is declared on creds: {}", short(&r, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "mcp_client.tools", "id": "mcp", "url": fake.url(),
                       "credentials": {"store": "creds", "ref": "mcp"}, "can": {"creds": get()}}))
        .await?;
    c.need(rec["id"] == "mcp", format!("create mcp: {}", short(&rec, 200)));

    // 6 · lines: an agent holding none reaches neither the key nor the connector
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": STRANGER})).await?;
    let sr = hk.send(STRANGER, json!({"type": "reflect"})).await?;
    c.need(rec["id"] == STRANGER && !truthy(&sr["can"]), format!("create {STRANGER} (no line): {}", short(&rec, 200)));
    let got = via(hk, STRANGER, "creds", json!({"type": "get", "ref": "mcp"})).await?;
    c.need(is_unknown_to_agent(&got, "creds") && !got.to_string().contains(&key),
           format!("no `creds` line: the store answers unknown: {}", short(&got, 200)));
    let got = via(hk, STRANGER, "mcp", json!({"type": "boot"})).await?;
    c.need(is_unknown_to_agent(&got, "mcp"), format!("no `mcp` line: the connector answers unknown: {}", short(&got, 200)));

    // 1 · boot = discover + every page of tools/list. The kernel boots `mcp` itself at its
    // create (a lifecycle `boot`, deferred): that listing ends first, so the pages counted
    // below are this boot's own and not two listings interleaved
    c.need(fake.calls_beyond("tools/list", 3, 30.0).await, "the create's own boot lists every page");
    let boot = hk.send("mcp", json!({"type": "boot"})).await?;
    c.need(boot["tools"] == json!(SERVED), format!("boot lists the servable tools: {}", short(&boot, 300)));
    let mut skipped: Vec<String> = boot["skipped"].as_array().into_iter().flatten().filter_map(|s| s["name"].as_str().map(str::to_string)).collect();
    skipped.sort();
    skipped.dedup();
    c.need(skipped == ["bad_header", "fail", "ps", "reflect"], format!("skipped and named: {skipped:?}"));
    c.need(boot["server"] == json!({"name": "e2e-fake", "version": "1"}), "serverInfo carried");
    let all: Vec<Value> = fake.calls("tools/list").iter().map(|(_, b)| b["params"]["cursor"].clone()).collect();
    let cursors = all[all.len().saturating_sub(4)..].to_vec();
    c.need(cursors == [Value::Null, json!("3"), json!("6"), json!("9")], format!("tools/list paged by cursor: {} (every tools/list cursor in order: {})", Value::Array(cursors.clone()), Value::Array(all.clone())));

    // 2 · docs: the agent's own table (`reflect` with `part`)
    let d = hk.send("mcp", json!({"type": "reflect", "part": "docs"})).await?;
    let verbs = d["verbs"].as_object().cloned().unwrap_or_default();
    let mut names: Vec<&str> = verbs.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut want: Vec<&str> = ["reflect", "boot"].iter().copied().chain(SERVED).collect();
    want.sort_unstable();
    c.need(names == want, format!("reflect mcp part=docs: {names:?} ({})", if verbs.is_empty() { short(&d, 200) } else { String::new() }));
    c.need(verbs.get("get_weather").and_then(Value::as_str) == Some("args: city:string (req), days:int?, region:string? — Current weather for a city"),
           format!("a tool's signature from its schema: {:?}", verbs.get("get_weather")));
    let rf = hk.send("mcp", json!({"type": "reflect"})).await?;
    c.need(rf["tools"] == 8, format!("reflect: {}", short(&rf, 200)));

    // 3 · a call: arguments, Mcp-Name, Mcp-Param-Region
    let w = hk.send("mcp", json!({"type": "get_weather", "city": "Kyiv", "region": "eu-1"})).await?;
    c.need(w.data == json!({"content": [{"type": "text", "text": "sunny in Kyiv"}]}), format!("get_weather: {}", w.data));
    let (h, b) = fake.calls("tools/call").last().cloned().unwrap_or((json!({}), json!({"params": {}})));
    c.need(b["params"]["arguments"] == json!({"city": "Kyiv", "region": "eu-1"}), "arguments → tools/call");
    c.need(h["mcp-name"] == "get_weather" && h["mcp-param-region"] == "eu-1",
           format!("Mcp-Name / Mcp-Param-Region: {} {}", h["mcp-name"], h["mcp-param-region"]));

    // 4 · every result mapping
    let f = hk.send("mcp", json!({"type": "fail"})).await?;
    c.need(f["error"] == "no such city", format!("isError → error: {}", f.data));
    let s = hk.send("mcp", json!({"type": "structured"})).await?;
    c.need(s["structured"] == json!({"t": 21}), format!("structuredContent → structured: {}", s.data));
    let p = hk.send("mcp", json!({"type": "picture"})).await?;
    let mut pkeys: Vec<&str> = p.as_object().into_iter().flat_map(|m| m.keys().map(String::as_str)).collect();
    pkeys.sort_unstable();
    println!("  picture reply keys: {pkeys:?} → {} (+ {} body bytes)", short(&p, 300), p.bytes.as_ref().map_or(0, Vec::len));
    let content = p["content"].as_array().cloned().unwrap_or_default();
    c.need(p.bytes.as_deref() == Some(PNG), "the first image arrives as raw bytes, the reply's `bytes`");
    let first = content.first().cloned().unwrap_or(json!({}));
    c.need(first["body"] == "bytes" && first["size"] == PNG.len(), format!("the image names its body: {first}"));
    let later = content.get(1).map_or(json!({}), |x| or_empty(&x["resource"]));
    c.need(later["size"] == PNG.len() && later.get("omitted").is_some(), format!("a later binary item is omitted: {later}"));
    let st = hk.send("mcp", json!({"type": "stream"})).await?;
    c.need(st.data == json!({"content": [{"type": "text", "text": "done"}]}), format!("an SSE answer settles: {}", st.data));
    let a = hk.send("mcp", json!({"type": "ask"})).await?;
    c.need(a["input_required"]["requestState"] == "st-1", format!("input_required: {}", a.data));
    // no `city`: the kernel refuses it from the declared schema, before the server
    // (the server's own -32602 is proved by a call that passes the schema)
    for (verb, args, reason) in [
        ("weird", json!({}), "transport_error"),
        ("cut", json!({}), "transport_closed"),
        ("get_weather", json!({}), "missing_arg"),
        ("get_weather", json!({"city": "Nowhere"}), "bad_arg"),
        ("no_such_tool", json!({}), "unhandled"),
    ] {
        let mut payload = json!({"type": verb});
        payload.as_object_mut().expect("a map").extend(args.as_object().cloned().unwrap_or_default());
        let out = hk.send("mcp", payload).await?;
        c.need(out["reason"] == reason, format!("{verb} {args} → {reason}: {}", short(&out, 200)));
    }

    // 5 · the key
    let mine = fake.all();
    c.need(mine.iter().all(|(h, _)| hdr(h, "authorization") == Some(&format!("Bearer {key}"))),
           format!("Bearer key on every one of {} requests", mine.len()));
    c.need(mine.iter().all(|(h, _)| hdr(h, "mcp-protocol-version") == Some(PROTOCOL)), "MCP-Protocol-Version on every request");
    let ledger = hk.send("kernel", json!({"type": "ledger"})).await?;
    c.need(!ledger.data.to_string().contains(&key), "the key never lands in the ledger");
    let before = fake.all().len();
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "mcp_client.tools", "id": "mcp_keyless", "url": fake.url()}))
        .await?;
    c.need(rec["id"] == "mcp_keyless" && !truthy(&rec["can"]), format!("create mcp_keyless (no credentials, no line): {}", short(&rec, 200)));
    let kl = hk.send("mcp_keyless", json!({"type": "boot"})).await?;
    c.need(kl["reason"] == "unauthorized" && kl["http_status"] == 401, format!("keyless → 401 unauthorized: {}", kl.data));
    let keyless: Vec<(Value, Value)> = fake.all()[before..].to_vec();
    c.need(!keyless.is_empty() && keyless.iter().all(|(h, _)| h.get("authorization").is_none()),
           format!("a record without credentials sends no key ({} requests)", keyless.len()));

    let md = hk.send("mcp", json!({"type": "reflect"})).await?;
    c.need(fake.calls("initialize").is_empty(), format!("the client never sends initialize: {}", md.data));

    // the key in no file of the state folder (records, store tables, the message log) —
    // that covers `mcp`'s own `get` rows, which `rest`'s ledger does not show
    let code = hk.stop().await?;
    println!("  kernel stopped (exit {code})");
    let files: Vec<std::path::PathBuf> = oslayer::walk(&work.join(".fantastic")).into_iter().filter(|f| f.is_file()).collect();
    let held: Vec<String> = files
        .iter()
        .filter(|f| std::fs::read(f).map_or(true, |b| b.windows(key.len()).any(|w| w == key.as_bytes())))
        .map(|f| f.strip_prefix(work).unwrap_or(f).display().to_string())
        .collect();
    c.need(!files.is_empty() && held.is_empty(), format!("the key is in no file of the state folder (an unreadable file counts as holding it) ({} files): {held:?}", files.len()));
    Ok(())
}
