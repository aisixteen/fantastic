//! THE METER — what each test cost the model, per request (ported from `helpers/meter.py`
//! and the report in `agentic::pricing`, #779).
//!
//! * [`server`] — the forwarder the launcher starts when `E2E_METER=1`
//!   (`fantastic-e2e meter --port P --upstream URL --out meter.jsonl`): every request of a
//!   test lands in `meter.jsonl` under the test's name, and as `passes/<tag>/NNN.txt`
//!   beside it. BYTE-COMPATIBLE with the Python meter: the rig's scripts read both.

pub mod server;

/// `fantastic-e2e meter …`: serve until stopped (SIGTERM).
#[must_use]
pub fn serve_main(args: &[String]) -> i32 {
    let mut port: Option<u16> = None;
    let mut upstream: Option<String> = None;
    let mut out: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let val = |v: Option<&String>| v.cloned();
        match a.as_str() {
            "--port" => port = val(it.next()).and_then(|v| v.parse().ok()),
            "--upstream" => upstream = val(it.next()),
            "--out" => out = val(it.next()),
            other => {
                eprintln!("meter: unknown argument {other:?}");
                return 2;
            }
        }
    }
    let (Some(port), Some(upstream), Some(out)) = (port, upstream, out) else {
        eprintln!("usage: fantastic-e2e meter --port P --upstream URL --out meter.jsonl");
        return 2;
    };
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("meter: no runtime: {e}");
            return 1;
        }
    };
    match rt.block_on(server::serve(port, upstream.trim_end_matches('/'), std::path::Path::new(&out))) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("meter: {e}");
            1
        }
    }
}
