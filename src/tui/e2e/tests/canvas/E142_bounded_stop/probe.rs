//! E142 bounded_stop — #562: a signal stop is bounded.
//!
//! Why whole product: real SIGTERM signals are sent to the kernel process with a call in flight, and exit codes, the lock and the web host's record are read.
//!
//! A stub model answers the first call after 10 s, and later ones never, so a call is in flight at the stop: a chat seeded under the canvas
//! (its provider line declared in its own record) is sent a message through the page's route, and
//! its pass puts a `complete` in flight at its provider.
//! a) SIGTERM with a 10 s pass in flight: the stop waits for the pass, which finishes (it is not
//!    cancelled: the kernel's own record says how the call ended), exits 0 inside the 120 s grace,
//!    the lock released and naming the host no more.
//! b) SIGTERM, then, once a call is refused (the stop has begun), SIGTERM again: the second
//!    hurries the stop (#1153: the call in flight is no longer waited for, it is cancelled and
//!    settled, and the rows are still flushed), which exits 0, the lock released and naming the
//!    host no more.
//!
//! How a call ended, and when, is read from the kernel's record (`kernel_memory.db`), not from how
//! long the stop took: after the calls ended the stop closes its stores, and their disk syncs take
//! what the disk needs.

use fantastic_e2e::browser::canvas::tail_of;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::mocks::{Mock, Plan, DONE};
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::process::Stdio;
use tokio::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PROBE: Probe = Probe { id: "bounded_stop", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The seeded chat, and its provider beneath it.
const CHAT: &str = "c562";

/// The chat and its provider as record files, every line declared in the records themselves.
fn seed_chat(rig: &Rig, stub_url: &str) -> Result<()> {
    let provider = format!("{CHAT}_provider");
    let mem = json!({"call": ["append", "read", "copy", "search"]});
    let chat = json!({"id": CHAT, "handler_module": "ai_chat.tools", "model": "stub", "context_window": 32768,
        "memory_store_id": "memory", "file_bridge_id": "prompt_file", "system_prompt_file": "prompt.md", "provider_id": provider,
        "can": {"memory": mem, "prompt_file": {"call": ["read", "watch"]}, provider.as_str(): {"call": ["complete", "watch", "capabilities"]}}});
    let backend = json!({"id": provider, "handler_module": "vllm_backend.tools", "endpoint": stub_url, "model": "stub", "context_window": 32768, "max_tokens": 4096,
        "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory", "can": {"memory": mem}});
    rig.seed_host_agent(FOLDER, &chat)?;
    rig.seed_host_agent(&format!("{FOLDER}/agents/{CHAT}"), &backend)
}

/// The root's AI as record files: a chat `ai` the root holds and its provider `ai_provider`
/// beneath it (the model's endpoint, #615), every line declared in the records themselves.
fn seed_root_ai(rig: &Rig, stub_url: &str) -> Result<()> {
    let mem = json!({"call": ["append", "read", "copy", "search"]});
    let chat = json!({"id": "ai", "handler_module": "ai_chat.tools", "model": "stub", "context_window": 32768,
        "memory_store_id": "memory", "provider_id": "ai_provider",
        "can": {"memory": mem, "ai_provider": {"call": ["complete", "watch", "capabilities"]}}});
    let backend = json!({"id": "ai_provider", "handler_module": "vllm_backend.tools", "endpoint": stub_url, "model": "stub", "context_window": 32768,
        "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory", "can": {"memory": mem}});
    rig.seed_host_agent("", &chat)?;
    rig.seed_host_agent("agents/ai", &backend)
}

/// A message to the chat through the page's route, then wait (60 s) until the stub has seen a POST past `n`.
/// What the send answered and, when no POST came within the guard, the chat's own state then
/// (so a send that never reached the model says where it stopped).
async fn in_flight(rig: &Rig, stub: &Mock, n: usize) -> Result<Value> {
    let sent = rig.cell_call(CHAT, json!({"type": "send", "client_id": "cli", "text": "hello"})).await?;
    if sent.get("error").is_some() {
        return Err(format!("the chat refused the message: {sent}").into());
    }
    // the stub's own arrivals wake the read; 60 s is the guard
    stub.until(|m| m.posts() > n, Duration::from_secs(60)).await;
    if stub.posts() > n {
        return Ok(json!({"sent": sent}));
    }
    let state = rig.cell_call(CHAT, json!({"type": "reflect"})).await?;
    Ok(json!({"sent": sent, "no POST; the chat then": state}))
}

/// The pid the lock file `lock` names (`pid: N`), or `None` once it is released.
fn lock_holder(lock: &std::path::Path) -> Option<u64> {
    let v: Value = serde_yaml::from_str(&std::fs::read_to_string(lock).ok()?).ok()?;
    v.get("pid").and_then(Value::as_u64)
}

/// The port the web host's record `web` holds, or `None` while it holds none.
fn web_port(web: &std::path::Path) -> Option<u64> {
    let v: Value = serde_yaml::from_str(&std::fs::read_to_string(web).ok()?).ok()?;
    v.get("port").and_then(Value::as_u64)
}

/// How the last model call (`complete` on the chat's provider) of the stopped host ended, and when
/// (epoch seconds), as the kernel's record holds it; `None` when it holds no ending of it.
fn last_call_ended(db: &std::path::Path) -> Option<(String, f64)> {
    let db = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let of = |kind: &str| -> Option<Vec<Value>> {
        let mut q = db.prepare("SELECT doc FROM rows WHERE json_extract(doc, '$.\"kind\"') = ?1 ORDER BY id").ok()?;
        let docs = q.query_map([kind], |r| r.get::<_, String>(0)).ok()?.flatten().collect::<Vec<_>>();
        Some(docs.iter().filter_map(|d| serde_json::from_str(d).ok()).collect())
    };
    let provider = format!("{CHAT}_provider");
    let call = of("call")?.into_iter().rev().find(|r| r["verb"] == "complete" && r["agent"] == provider.as_str())?;
    let end = of("settle")?.into_iter().find(|r| r["parent"] == call["id"])?;
    Some((end["outcome"]["status"].as_str()?.to_string(), end["ts"].as_f64()?))
}

/// A cheap call (the leg reflects itself).
fn ping() -> Value {
    json!({"target": "mcp", "payload": {"type": "reflect"}})
}

/// `fantastic send` of [`ping`] again and again, each a round trip, until one is not
/// accepted or `guard` passes: whether it was refused as draining (the stop has begun), and
/// what it said.
async fn until_refused(rig: &Rig, guard: Duration) -> Result<(bool, String)> {
    let t0 = Instant::now();
    let mut said = String::new();
    while t0.elapsed() < guard {
        let out = Command::new(&rig.binary).arg("send").arg(ping().to_string()).current_dir(&rig.proj).envs(rig.env()).stdin(Stdio::null()).output().await?;
        said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() {
            return Ok((said.contains("draining"), said));
        }
    }
    Ok((false, said))
}

async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let lock = rig.proj.join(".fantastic").join("lock.yaml");
    let web = rig.proj.join(".fantastic").join("agents").join("web").join("agent.yaml");
    let record = rig.proj.join(".fantastic").join("kernel_memory.db");
    // first boot: the store from the blueprint; its web host binds a port the OS picks and records it
    let mut first = rig.launch(&["canvas".to_string()]).await?;
    let port = u64::from(rig.port);
    first.stop().await;
    // the root's AI as its records: a chat `ai` and its provider `ai_provider`
    seed_root_ai(rig, &stub.url())?;
    // the chat that puts the call in flight is seeded whole, with its own lines
    seed_chat(rig, &stub.url())?;

    // a) a clean stop with a call in flight
    let mut host = rig.launch(&["canvas".to_string()]).await?;
    // the launch returned on the canvas said (the web boot's settle, #920): the lock and the
    // web record's port are read from the state folder; a file's arrival is the event, the
    // guard only bounds it
    let up = fantastic_e2e::fswatch::until(&rig.proj.join(".fantastic"), || lock.exists() && web_port(&web) == Some(port), 30.0).await;
    info.insert("a0".into(), json!({"lock": lock.exists(), "web port": web_port(&web)}));
    r.set("a0 the lock and the web record's port exist while it runs", up);
    let pid = u64::from(host.pid());
    let n = stub.posts();
    let a_send = in_flight(rig, stub, n).await?;
    info.insert("a send".into(), a_send);
    r.set("a1 the model call is in flight (a POST arrived)", stub.posts() > n);
    let t0 = Instant::now();
    host.term();
    let rc = host.wait(130.0).await.ok_or("the host did not exit in 130 s")?;
    let dt = t0.elapsed().as_secs_f64();
    info.insert("a".into(), json!({"rc": rc, "dt": (dt * 100.0).round() / 100.0}));
    r.set("a2 a clean stop exits 0", rc == 0);
    // the pass is held 10 s from its start: it ends before the quiesce limit (15 s) cancels it
    r.set("a3 it waited for the pass", dt >= 6.0);
    let ended = last_call_ended(&record);
    info.insert("a the call ended".into(), json!(ended));
    r.set("a3b the pass was not cancelled (the kernel's record: completed)", ended.is_some_and(|(how, _)| how == "completed"));
    r.set("a4 under the grace", dt < 120.0);
    r.set("a5 the lock is released", !lock.exists());
    r.set("a6 the lock names the host no more", lock_holder(&lock) != Some(pid));

    // b) a second signal hurries the stop. The first run's pass was cut mid-call, so this boot may itself put a call
    // in flight (the chat's restart notice): the count is taken BEFORE the boot, and the message
    // is sent regardless (it is queued behind that pass)
    let n = stub.posts();
    let mut host = rig.launch(&["canvas".to_string()]).await?;
    info.insert("b posts at boot".into(), json!([n, stub.posts()]));
    let b_send = in_flight(rig, stub, n).await?;
    info.insert("b send".into(), b_send);
    info.insert("b posts after send".into(), json!(stub.posts()));
    r.set("b0 the model call is in flight (a POST arrived)", stub.posts() > n);
    let pid = u64::from(host.pid());
    host.term();
    // the second must land after the first was taken: the kernel's own answer is the mark
    // (once its clean stop runs it drains, and a call is no longer accepted, #842)
    let taken = until_refused(rig, Duration::from_secs(10)).await?;
    info.insert("b taken".into(), json!(tail_of(&taken.1, 300)));
    r.set("b0b the first signal is taken (a call is refused)", taken.0);
    let (t1, second) = (Instant::now(), SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64());
    host.term();
    let rc2 = host.wait(30.0).await.ok_or("the host did not exit in 30 s")?;
    let dt2 = t1.elapsed().as_secs_f64();
    info.insert("b".into(), json!({"rc": rc2, "dt2": (dt2 * 100.0).round() / 100.0}));
    // hurried, not cut: the stop runs to its end (the rows flushed), so it exits 0
    r.set("b1 a second signal hurries the stop, which exits 0", rc2 == 0);
    // without the second signal it would be cancelled at the quiesce limit, 15 s after the first
    let ended = last_call_ended(&record).map(|(how, at)| (how, ((at - second) * 100.0).round() / 100.0));
    info.insert("b the call ended, after the second signal".into(), json!(ended));
    r.set("b2 the call in flight is not waited for (the kernel's record: cancelled, soon)", ended.is_some_and(|(how, after)| how == "cancelled" && after < 10.0));
    r.set("b3 the lock is released", !lock.exists());
    r.set("b4 the lock names the host no more", lock_holder(&lock) != Some(pid));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    rig.make_home()?;
    // the stub holds its answers: a call is in flight at the stop
    let stub = Mock::vllm("stub").await?;
    // the first call is a 10 s pass; the ones after it never answer
    let first = std::sync::atomic::AtomicBool::new(true);
    stub.set_script(move |_| {
        let held = if first.swap(false, std::sync::atomic::Ordering::SeqCst) { 10.0 } else { 120.0 };
        (DONE.to_string(), Plan::stalled(held))
    });
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    if !r.all() || res.is_err() {
        // the evidence of a call that never reached the model: what `send` said, what the host said last
        let sl = rig.art.join("send.log");
        println!("send.log:\n{}", if sl.exists() { tail_of(&read_lossy(&sl), 1500) } else { "(none)".to_string() });
        println!("host log (tail):\n{}", tail_of(&read_lossy(&rig.log), 1500));
    }
    stub.stop();
    res?;
    rig.summary.insert("checks".into(), r.to_value());
    rig.summary.insert("info".into(), Value::Object(info));
    Ok(rig.finish(r.all(), &r.note_all()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ping_is_a_reflect_of_the_leg_itself() {
        assert_eq!(ping(), json!({"target": "mcp", "payload": {"type": "reflect"}}));
    }
}
