//! kernel/recall_scale — a FRESH execution name vs the stored-call count. NO MODEL. Run SOLO.
//!
//! Why whole product: thousands of REST calls over keep-alive connections load the packaged host's memory store, and the timing of a fresh execution name is measured on the running product.
//!
//! On the PACKAGED rust host, every call through `web_rest`:
//!
//!   1. FILL the kernel's memory store with `call` rows: `reflect tree=none` on a small
//!      agent (`pad`, a `ram_store` child of the `rest` leg), 16 clients on keep-alive
//!      connections (a fresh TCP connection per call exhausts the client's ephemeral
//!      ports at this volume), up to each checkpoint in `CHECKPOINTS`. One REST call
//!      stores more than one `call` row, so the rows-per-call ratio is MEASURED once and
//!      the fill sized from it;
//!   2. COUNT the stored calls from the store itself: `dump` of `memory`, the kernel's
//!      own (`<guid>|kernel`) non-internal `call` rows — every one of them is a row
//!      `recall_executions` scans — polled until the flush has caught up;
//!   3. TIME `N_TIMED` calls each carrying a FRESH execution name (a uuid on
//!      `X-Fantastic-Execution-Id`) and `N_TIMED` unnamed calls, one at a time.
//!
//! Checks: the count reached every checkpoint (nothing pruned below it).

use fantastic_e2e::host::{ensure_runtime, is_ack, runtime, Call, HostKernel, EXEC_ID_HEADER};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::stores::MEMORY;
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, ws, Result};
use futures_util::future::join_all;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const PROBE: Probe = Probe { id: "recall_scale", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PAD: &str = "pad";
const CHECKPOINTS: [u64; 4] = [0, 10_000, 50_000, 100_000];
const N_TIMED: usize = 20;
const THREADS: usize = 16;
/// Calls issued to measure how many `call` rows one REST call stores.
const CALIBRATE: u64 = 500;
/// Seconds to wait for the flush to catch up with the fill.
const FLUSH_WAIT: f64 = 120.0;

/// One keep-alive REST connection.
struct Conn {
    port: u16,
    s: Option<TcpStream>,
}

impl Conn {
    fn new(port: u16) -> Self {
        Self { port, s: None }
    }

    fn fresh(&mut self) {
        self.s = None;
    }

    /// One request/response, bounded by 600 s. An error that starts with `stale:` means
    /// the kept-alive connection died before the server read anything: the POST never ran.
    async fn exchange(&mut self, req: &[u8]) -> Result<(u16, Vec<u8>)> {
        tokio::time::timeout(Duration::from_secs(600), self.exchange_inner(req))
            .await
            .map_err(|_| "the REST exchange did not finish in 600 s")?
    }

    async fn exchange_inner(&mut self, req: &[u8]) -> Result<(u16, Vec<u8>)> {
        if self.s.is_none() {
            self.s = Some(TcpStream::connect(("127.0.0.1", self.port)).await?);
        }
        let s = self.s.as_mut().expect("connected");
        if let Err(e) = s.write_all(req).await {
            return Err(format!("stale: {e}").into());
        }
        let mut buf: Vec<u8> = Vec::new();
        let (status, head_len, len, chunked) = loop {
            let mut hs = [httparse::EMPTY_HEADER; 64];
            let mut r = httparse::Response::new(&mut hs);
            if let httparse::Status::Complete(n) = r.parse(&buf)? {
                let mut len = 0usize;
                let mut chunked = false;
                for h in r.headers.iter() {
                    if h.name.eq_ignore_ascii_case("content-length") {
                        len = String::from_utf8_lossy(h.value).trim().parse()?;
                    } else if h.name.eq_ignore_ascii_case("transfer-encoding") {
                        chunked = String::from_utf8_lossy(h.value).to_ascii_lowercase().contains("chunked");
                    }
                }
                break (r.code.unwrap_or(0), n, len, chunked);
            }
            let mut chunk = [0u8; 8192];
            let n = s.read(&mut chunk).await?;
            if n == 0 {
                if buf.is_empty() {
                    return Err("stale: the connection closed before any response".into());
                }
                return Err("the connection closed before the response head".into());
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let body = if chunked {
            loop {
                if let Some(b) = try_dechunk(&buf[head_len..]) {
                    break b;
                }
                let mut chunk = [0u8; 8192];
                let n = s.read(&mut chunk).await?;
                if n == 0 {
                    return Err("the connection closed inside a chunked body".into());
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        } else {
            while buf.len() < head_len + len {
                let mut chunk = [0u8; 8192];
                let n = s.read(&mut chunk).await?;
                if n == 0 {
                    return Err("the connection closed inside the body".into());
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            buf[head_len..head_len + len].to_vec()
        };
        Ok((status, body))
    }

    /// `HostKernel::send`'s JSON path on this KEEP-ALIVE connection: the POST's ACK,
    /// then the call's result off the leg's settle stream. A connection the server
    /// closed while idle is replaced once.
    async fn post(&mut self, hk: &HostKernel, target: &str, payload: &Value, exec: Option<&str>) -> Result<Value> {
        let follow = hk.settles().await?;
        let body = serde_json::to_vec(payload)?;
        let mut head = format!(
            "POST /rest/{target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            self.port,
            body.len()
        );
        if let Some(e) = exec {
            head.push_str(&format!("{EXEC_ID_HEADER}: {e}\r\n"));
        }
        head.push_str("\r\n");
        let mut req = head.into_bytes();
        req.extend_from_slice(&body);
        let (status, raw) = match self.exchange(&req).await {
            Ok(r) => r,
            // only a connection that died before the server read the request is retried:
            // a POST that ran is never sent twice
            Err(e) if e.to_string().starts_with("stale:") => {
                self.fresh();
                self.exchange(&req).await?
            }
            Err(e) => return Err(e),
        };
        if status != 200 {
            let text: String = String::from_utf8_lossy(&raw).chars().take(300).collect();
            return Ok(json!({"error": format!("HTTP {status}"), "body": text}));
        }
        let ack: Value = if raw.is_empty() { Value::Null } else { serde_json::from_slice(&raw)? };
        if !is_ack(&ack) {
            return Ok(ack);
        }
        Ok(follow.wait(&ack["pid"], Duration::from_secs(600)).await?.data)
    }
}

/// The de-chunked body when the whole chunked body has arrived.
fn try_dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n")?;
        let size = usize::from_str_radix(String::from_utf8_lossy(&b[..eol]).split(';').next()?.trim(), 16).ok()?;
        b = &b[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        if b.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&b[..size]);
        b = &b[size + 2..];
    }
}

/// (median ms, p95 ms) of seconds.
fn ms_stats(xs: &[f64]) -> (f64, f64) {
    let mut s = xs.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    let med = if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 };
    let p95 = s[(0.95 * (n - 1) as f64).round().min((n - 1) as f64) as usize];
    (med * 1000.0, p95 * 1000.0)
}

async fn call(conn: &mut Conn, hk: &HostKernel, exec: Option<&str>) -> Result<f64> {
    let t = Instant::now();
    let r = conn.post(hk, PAD, &json!({"type": "reflect", "tree": "none"}), exec).await?;
    let dt = t.elapsed().as_secs_f64();
    if r["id"] != PAD {
        return Err(format!("reflect {PAD} (execution_id={exec:?}): {}", short(&r, 200)).into());
    }
    Ok(dt)
}

/// The kernel's non-internal `call` rows in its memory store, from `dump`; and whether
/// the row `marker` is among the dumped rows.
async fn stored_calls(conn: &mut Conn, hk: &HostKernel, marker: i64) -> Result<(u64, f64, bool)> {
    conn.fresh();
    let t = Instant::now();
    let r = conn.post(hk, MEMORY, &json!({"type": "dump"}), None).await?;
    let dt = t.elapsed().as_secs_f64();
    let rows = r["tables"]["rows"].as_array().ok_or_else(|| format!("memory dump: {}", short(&r, 200)))?;
    let has = rows.iter().any(|x| x["row"]["id"].as_i64() == Some(marker));
    let n = rows
        .iter()
        .filter(|x| {
            x["owner"].as_str().unwrap_or("").splitn(2, '|').last() == Some("kernel")
                && x["row"]["kind"] == "call"
                && !fantastic_e2e::value::truthy(&x["row"]["internal"])
        })
        .count();
    Ok((n as u64, dt, has))
}

/// The store once the flush has caught up, EVENT-DRIVEN: a MARKER call's own row is in
/// it. The flusher writes rows in order, one batch per wake, so the marker landing
/// proves every row minted before it landed too (`HostKernel::flushed`'s rule); the
/// count is read off the dump that holds it, never after a beat. Each dump is itself a
/// new row, so it wakes the flusher: the marker lands on the next batch. FLUSH_WAIT is
/// the guard.
async fn settled(conn: &mut Conn, hk: &HostKernel) -> Result<(u64, f64)> {
    let end = Instant::now() + Duration::from_secs_f64(FLUSH_WAIT);
    let ack = hk.post(PAD, json!({"type": "reflect", "tree": "none"}), &Call::default()).await?;
    let Some(marker) = ack["pid"].as_i64() else {
        return Err(format!("settled: the marker call was refused: {}", short(&ack, 200)).into());
    };
    // the marker's own settle first (its row is minted by then), so the heavy dumps
    // start when the marker can be in the store; a cut wait just goes to the dumps
    let left = end.saturating_duration_since(Instant::now());
    let _ = hk.settles().await?.wait(&ack["pid"], left).await;
    loop {
        let (n, dump_s, has) = stored_calls(conn, hk, marker).await?;
        if has || Instant::now() >= end {
            return Ok((n, dump_s));
        }
    }
}

async fn fill(hk: &HostKernel, k: u64, cp: u64) -> Result<()> {
    let t = Instant::now();
    let mut done = 0u64;
    while done < k {
        let chunk = 10_000.min(k - done);
        let next = AtomicUsize::new(0);
        let workers = (0..THREADS).map(|_| async {
            let mut conn = Conn::new(hk.port);
            loop {
                if next.fetch_add(1, Ordering::Relaxed) as u64 >= chunk {
                    return Ok::<(), fantastic_e2e::Error>(());
                }
                call(&mut conn, hk, None).await?;
            }
        });
        for r in join_all(workers).await {
            r?;
        }
        done += chunk;
        println!("     fill {done}/{k} calls toward {cp} · {:.0}s", t.elapsed().as_secs_f64());
    }
    Ok(())
}

#[derive(Debug)]
struct Row {
    checkpoint: u64,
    stored: u64,
    fresh: (f64, f64),
    plain: (f64, f64),
    fill_s: f64,
    fill_calls: u64,
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-recall-scale-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let mut table: Vec<Row> = Vec::new();
    let out = steps(&hk, &mut c, &mut table, &name).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    println!("\n  TABLE {name}");
    println!("  checkpoint   stored  fresh med/p95 ms   unnamed med/p95 ms   fill s");
    for r in &table {
        println!(
            "  {:>10} {:>8}  {:>8.2} /{:>8.2}   {:>8.2} /{:>8.2}   {:>6.1}",
            r.checkpoint, r.stored, r.fresh.0, r.fresh.1, r.plain.0, r.plain.1, r.fill_s
        );
    }
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, c: &mut Checks, table: &mut Vec<Row>, name: &str) -> Result<()> {
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "ram_store.tools", "id": PAD})).await?;
    c.need(rec["id"] == PAD, format!("create {PAD}: {}", short(&rec, 160)));
    let mut conn = Conn::new(hk.port);
    let mut ratio = 0.0f64;
    let (mut n, mut dump_s) = settled(&mut conn, hk).await?;
    for cp in CHECKPOINTS {
        if ratio == 0.0 && cp > 0 {
            // the count is read here once more only for the rows-per-call calibration below;
            // later checkpoints size their fill from the last settled count
            (n, dump_s) = settled(&mut conn, hk).await?;
        }
        let mut todo = 0u64;
        let t = Instant::now();
        if cp > n && ratio == 0.0 {
            // one measured batch: how many stored rows one REST call makes
            fill(hk, CALIBRATE, cp).await?;
            let (n1, d) = settled(&mut conn, hk).await?;
            dump_s = d;
            ratio = (n1 as f64 - n as f64) / CALIBRATE as f64;
            if ratio <= 0.0 {
                return Err(format!("the rows-per-call ratio is {ratio} ({n} → {n1} over {CALIBRATE}): nothing is stored per call").into());
            }
            println!("     {ratio:.2} stored call rows per REST call ({n} → {n1} over {CALIBRATE})");
            todo = CALIBRATE;
            n = n1;
        }
        for _ in 0..5 {
            // top up: the ratio is a measurement, not exact
            if n >= cp {
                break;
            }
            let k = ((cp - n) as f64 / ratio).ceil() as u64;
            fill(hk, k, cp).await?;
            todo += k;
            (n, dump_s) = settled(&mut conn, hk).await?;
        }
        let fill_s = t.elapsed().as_secs_f64();
        c.need(n >= cp, format!("checkpoint {cp}: the store holds {n} kernel call rows (dump {dump_s:.2}s; fill {todo} calls in {fill_s:.1}s)"));
        // measure
        conn.fresh();
        call(&mut conn, hk, None).await?; // opens the connection; not timed
        let mut named = Vec::new();
        for _ in 0..N_TIMED {
            named.push(call(&mut conn, hk, Some(&format!("recall-scale-{}", ws::token("r")))).await?);
        }
        let mut plain = Vec::new();
        for _ in 0..N_TIMED {
            plain.push(call(&mut conn, hk, None).await?);
        }
        let row = Row { checkpoint: cp, stored: n, fresh: ms_stats(&named), plain: ms_stats(&plain), fill_s, fill_calls: todo };
        println!(
            "  ROW {name}: {}",
            json!({"checkpoint": row.checkpoint, "stored": row.stored, "fresh_med_ms": row.fresh.0, "fresh_p95_ms": row.fresh.1,
                   "unnamed_med_ms": row.plain.0, "unnamed_p95_ms": row.plain.1, "fill_s": row.fill_s, "fill_calls": row.fill_calls})
        );
        table.push(row);
    }
    Ok(())
}
