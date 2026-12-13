//! E59 calc — behind a SEEDED six-button panel an AI writes a multi-function
//! math module and its own tests; the harness runs both, its hidden vectors, and
//! every button.
//!
//! Why whole product: a real model builds a calculator behind a seeded panel, and the harness presses every button in a real browser.

use fantastic_e2e::browser::dev_surface::{click_button, frame_eval};
use fantastic_e2e::browser::canvas::web_call;
use fantastic_e2e::browser::rig::{ask, Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{same as py_same, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "calc", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FNS: [&str; 6] = ["det", "factor", "simpson", "roots", "fib_mod", "gcd_lcm"];

const ASK: &str = "The panel `calc` has six buttons; each runs `python3 calc.py <fn> <json input>` on the exec agent `calc_exec` and shows the last line printed. Write calc.py (stdlib only) so every button works — each call prints ONE JSON line:\n- det: an integer matrix → its exact integer determinant\n- factor: an integer n ≥ 2 → [[p, e], …], primes ascending\n- simpson: {\"f\": a python expression in x (math names: sin, cos, exp, log, sqrt, pi), \"a\", \"b\", \"n\" (even)} → the composite Simpson integral, a float\n- roots: polynomial coefficients, highest power first → its distinct real roots, ascending, floats\n- fib_mod: [n, m] with n up to 10^18 → F(n) mod m (F(0)=0, F(1)=1)\n- gcd_lcm: a list of integers → [gcd, lcm]\nAlso write test_calc.py testing every function; `python3 test_calc.py` must exit 0. Run it.";

// ── the reference (hidden from the model) ────────────────────────────────────
/// The exact integer determinant (fraction-free elimination; the original used Fractions).
fn r_det(m: &Value) -> Value {
    let mut a: Vec<Vec<i128>> = m.as_array().into_iter().flatten().map(|r| r.as_array().into_iter().flatten().map(|x| i128::from(x.as_i64().unwrap_or(0))).collect()).collect();
    let n = a.len();
    let (mut sign, mut prev) = (1_i128, 1_i128);
    for k in 0..n.saturating_sub(1) {
        if a[k][k] == 0 {
            let Some(p) = (k + 1..n).find(|&r| a[r][k] != 0) else { return json!(0) };
            a.swap(k, p);
            sign = -sign;
        }
        for i in k + 1..n {
            for j in k + 1..n {
                a[i][j] = (a[i][j] * a[k][k] - a[i][k] * a[k][j]) / prev;
            }
        }
        prev = a[k][k];
    }
    let d = sign * a.last().and_then(|r| r.last()).copied().unwrap_or(1);
    json!(i64::try_from(d).unwrap_or(0))
}

fn r_factor(mut n: u64) -> Value {
    let (mut out, mut p) = (Vec::new(), 2_u64);
    while p * p <= n {
        let mut e = 0;
        while n.is_multiple_of(p) {
            n /= p;
            e += 1;
        }
        if e > 0 {
            out.push(json!([p, e]));
        }
        p += if p == 2 { 1 } else { 2 };
    }
    if n > 1 {
        out.push(json!([n, 1]));
    }
    Value::Array(out)
}

/// A python expression in `x` (the math names the probe allows): `+ - * / **`, unary signs, calls.
struct Expr<'a> {
    s: &'a [u8],
    i: usize,
    x: f64,
}

impl Expr<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i] == b' ' {
            self.i += 1;
        }
    }
    fn eat(&mut self, t: &str) -> bool {
        self.ws();
        if self.s[self.i..].starts_with(t.as_bytes()) {
            self.i += t.len();
            true
        } else {
            false
        }
    }
    fn expr(&mut self) -> f64 {
        let mut v = self.term();
        loop {
            if self.eat("+") {
                v += self.term();
            } else if self.eat("-") {
                v -= self.term();
            } else {
                return v;
            }
        }
    }
    fn term(&mut self) -> f64 {
        let mut v = self.unary();
        loop {
            self.ws();
            if self.s[self.i..].starts_with(b"**") {
                return v;
            }
            if self.eat("*") {
                v *= self.unary();
            } else if self.eat("/") {
                v /= self.unary();
            } else {
                return v;
            }
        }
    }
    fn unary(&mut self) -> f64 {
        if self.eat("-") {
            -self.unary()
        } else if self.eat("+") {
            self.unary()
        } else {
            self.power()
        }
    }
    fn power(&mut self) -> f64 {
        let b = self.atom();
        if self.eat("**") {
            b.powf(self.unary())
        } else {
            b
        }
    }
    fn atom(&mut self) -> f64 {
        self.ws();
        if self.eat("(") {
            let v = self.expr();
            self.eat(")");
            return v;
        }
        let st = self.i;
        if self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
            while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
                self.i += 1;
            }
            return std::str::from_utf8(&self.s[st..self.i]).unwrap_or("0").parse().unwrap_or(0.0);
        }
        while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_') {
            self.i += 1;
        }
        let name = std::str::from_utf8(&self.s[st..self.i]).unwrap_or("");
        if self.eat("(") {
            let a = self.expr();
            self.eat(")");
            return match name {
                "sin" => a.sin(),
                "cos" => a.cos(),
                "exp" => a.exp(),
                "log" => a.ln(),
                "sqrt" => a.sqrt(),
                _ => f64::NAN,
            };
        }
        match name {
            "x" => self.x,
            "pi" => std::f64::consts::PI,
            _ => f64::NAN,
        }
    }
}

fn eval_at(src: &str, x: f64) -> f64 {
    Expr { s: src.as_bytes(), i: 0, x }.expr()
}

fn r_simpson(q: &Value) -> f64 {
    let f = |x: f64| eval_at(q["f"].as_str().unwrap_or(""), x);
    let (a, b, n) = (q["a"].as_f64().unwrap_or(0.0), q["b"].as_f64().unwrap_or(0.0), q["n"].as_u64().unwrap_or(2));
    let h = (b - a) / n as f64;
    let mut sum = 0.0;
    for i in 1..n {
        sum += (if i % 2 == 1 { 4.0 } else { 2.0 }) * f(a + i as f64 * h);
    }
    h / 3.0 * (f(a) + f(b) + sum)
}

fn r_fib(q: &Value) -> Value {
    let (n, m) = (q[0].as_u64().unwrap_or(0), i128::from(q[1].as_u64().unwrap_or(1)));
    fn fd(k: u64, m: i128) -> (i128, i128) {
        if k == 0 {
            return (0, 1);
        }
        let (a, b) = fd(k >> 1, m);
        let c = (a * (2 * b - a)).rem_euclid(m);
        let d = (a * a + b * b).rem_euclid(m);
        if k & 1 == 1 {
            (d, (c + d).rem_euclid(m))
        } else {
            (c, d)
        }
    }
    json!(i64::try_from(fd(n, m).0.rem_euclid(m)).unwrap_or(0))
}

fn gcd(a: i128, b: i128) -> i128 {
    if b == 0 {
        a.abs()
    } else {
        gcd(b, a % b)
    }
}

fn r_gcd_lcm(xs: &Value) -> Value {
    let v: Vec<i128> = xs.as_array().into_iter().flatten().map(|x| i128::from(x.as_i64().unwrap_or(0))).collect();
    let g = v.iter().fold(0, |g, x| gcd(g, *x));
    let l = v.iter().fold(1, |l, x| l / gcd(l, *x) * x.abs());
    json!([i64::try_from(g).unwrap_or(0), i64::try_from(l).unwrap_or(0)])
}

/// The reference's answer, as JSON (a float for `simpson`).
fn reference(fn_: &str, q: &Value) -> Value {
    match fn_ {
        "det" => r_det(q),
        "factor" => r_factor(q.as_u64().unwrap_or(2)),
        "simpson" => json!(r_simpson(q)),
        "roots" => match q.to_string().as_str() {
            "[1,-6,11,-6]" => json!([1.0, 2.0, 3.0]),
            "[2,0,-8,0]" => json!([-2.0, 0.0, 2.0]),
            "[1,0,1]" => json!([]),
            _ => json!([1.0, 2.0]), // [1, -3, 2]
        },
        "fib_mod" => r_fib(q),
        _ => r_gcd_lcm(q),
    }
}

/// The hidden inputs.
fn hidden(fn_: &str) -> Vec<Value> {
    match fn_ {
        "det" => vec![
            json!([[3, 141, -59, 26, 535, 89], [79, 323, -84, 62, 64, 33], [-83, 27, 950, 288, 41, 97], [169, -399, 37, 510, 58, 20], [97, 494, 459, -230, 78, 164], [62, 86, 20, 89, 98, -628]]),
            json!([[1, 2, 3, 4], [2, 4, 6, 8], [0, 1, 5, 7], [3, 3, 3, 3]]),
        ],
        // 2 ** 10 * 3 ** 5 * 1000003
        "factor" => vec![json!(600_851_475_143_u64), json!(248_832_746_496_u64)],
        "simpson" => vec![json!({"f": "exp(-x*x)", "a": -2, "b": 2, "n": 1000}), json!({"f": "x**3*cos(x)+sqrt(x)", "a": 0, "b": 2, "n": 500})],
        "roots" => vec![json!([1, -6, 11, -6]), json!([2, 0, -8, 0]), json!([1, 0, 1])],
        "fib_mod" => vec![json!([1_000_000_000_000_000_000_u64, 1_000_000_007]), json!([90, 1_000_000_000_000_u64])],
        // [2 ** 40 * 3, 2 ** 20 * 35, 2 ** 30 * 11]
        _ => vec![json!([12, 18, 30]), json!([3_298_534_883_328_u64, 36_700_160, 11_811_160_064_u64])],
    }
}

/// The buttons' own inputs — not the hidden ones.
fn ui_input(fn_: &str) -> Value {
    match fn_ {
        "det" => json!([[2, 1], [1, 3]]),
        "factor" => json!(360),
        "simpson" => json!({"f": "sin(x)", "a": 0, "b": std::f64::consts::PI, "n": 100}),
        "roots" => json!([1, -3, 2]),
        "fib_mod" => json!([100, 1_000_000_007]),
        _ => json!([4, 6, 8]),
    }
}

fn float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

fn same(fn_: &str, got: &Value, want: &Value) -> bool {
    match fn_ {
        "simpson" => match (float(got), want.as_f64()) {
            (Some(g), Some(w)) => (g - w).abs() <= 1e-6 * w.abs().max(1.0),
            _ => false,
        },
        "roots" => match (got.as_array(), want.as_array()) {
            (Some(g), Some(w)) => g.len() == w.len() && g.iter().zip(w).all(|(g, w)| float(g).zip(w.as_f64()).is_some_and(|(g, w)| (g - w).abs() <= 1e-4)),
            _ => false,
        },
        _ => py_same(got, want),
    }
}

fn last_json(text: &str) -> Option<Value> {
    let line = text.trim().lines().rfind(|l| !l.trim().is_empty())?;
    serde_json::from_str(line).ok()
}

/// `python3 <args>` in `proj`: `(returncode, stdout + stderr)`; `(-1, "timeout")` past `timeout`.
async fn run(proj: &Path, args: &[&str], timeout: f64) -> (i32, String) {
    let child = tokio::process::Command::new("python3").args(args).current_dir(proj).kill_on_drop(true).output();
    match tokio::time::timeout(Duration::from_secs_f64(timeout), child).await {
        Ok(Ok(p)) => (p.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&p.stdout), String::from_utf8_lossy(&p.stderr))),
        Ok(Err(e)) => (-1, e.to_string()),
        Err(_) => (-1, "timeout".to_string()),
    }
}

// ── the seed: the exec agent and the six-button panel ────────────────────────
/// The exec that may run exactly the calc lines, under the canvas.
fn exec_record() -> Value {
    json!({"id": "calc_exec", "handler_module": "exec_bridge.tools", "parent_id": "canvas_root",
           "allowed": [r"^python3 calc\.py (det|factor|simpson|roots|fib_mod|gcd_lcm) \S+$", r"^python3 test_calc\.py$"],
           "cwd": ".", "inherit_env": ["*"]})
}

/// The panel's body: a button, its input and its output per function.
fn panel_html() -> String {
    let rows: String = FNS
        .iter()
        .map(|fn_| format!("<div><button id=b_{fn_}>{fn_}</button> <code>{}</code> → <span id=out_{fn_}></span></div>", ui_input(fn_)))
        .collect();
    format!("<h3>calc</h3>{rows}")
}

/// The buttons' inputs: a JSON object of `fn` to the JSON text of `UI[fn]`, with `, ` / `: ` separators.
fn inputs() -> String {
    format!(
        "{{{}}}",
        FNS.iter().map(|fn_| format!("{}: {}", serde_json::to_string(fn_).unwrap_or_default(), serde_json::to_string(&ui_input(fn_).to_string()).unwrap_or_default())).collect::<Vec<_>>().join(", ")
    )
}

/// The panel's renderer: a click asks its own agent to `run` the function on its input,
/// and shows the last line printed.
fn renderer() -> String {
    format!(
        r"export function mount(ctx) {{
  ctx.body.innerHTML = {};
  const IN = {};
  for (const fn in IN) ctx.root.getElementById('b_' + fn).onclick = async () => {{
    const out = ctx.root.getElementById('out_' + fn);
    out.textContent = '…';
    const r = await ctx.agent.call({{type: 'run', fn, input: IN[fn]}});
    out.textContent = r && r.line !== undefined ? r.line : JSON.stringify(r);
  }};
}}
",
        serde_json::to_string(&panel_html()).unwrap_or_default(),
        inputs()
    )
}

/// The panel's program: its web `run` runs `python3 calc.py <fn> <input>` on `calc_exec`
/// AS this agent (its one line there) and answers the job's last line.
const PROGRAM: &str = "import fantastic_agent as fa


def run(p):
    r = fa.send(\"calc_exec\", {\"type\": \"run\", \"command\": \"python3\", \"args\": [\"calc.py\", p.get(\"fn\", \"\"), p.get(\"input\", \"\")]}) or {}
    lines = r.get(\"lines\") or []
    if not lines:
        return {\"line\": \"\", \"reply\": r}
    last = lines[-1]
    return {\"line\": last.get(\"line\", \"\") if isinstance(last, dict) else str(last)}


fa.serve({}, web={\"run\": run})
";

/// The panel's line on the exec: `run` only.
fn panel_line() -> Value {
    json!({"display_name": "calc", "can": {"calc_exec": {"call": ["run"]}}})
}

async fn ui_values(pg: &Page) -> Result<Map<String, Value>> {
    let vals = frame_eval(pg, "JSON.stringify(Object.fromEntries([...document.querySelectorAll('[id^=out_]')].map(e=>[e.id.slice(4),e.textContent])))", None).await?;
    for v in vals {
        if let Some(s) = v.as_str().filter(|s| s.starts_with('{')) {
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(s) {
                if m.len() == FNS.len() {
                    return Ok(m);
                }
            }
        }
    }
    Ok(Map::new())
}

/// The ids of the AI agents in a tree answer: each object whose `handler_module` ends with `_backend.tools`, at any depth.
fn ai_ids(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Value::Object(m) => {
            if let (Some(id), true) = (m.get("id").and_then(Value::as_str), m.get("handler_module").and_then(Value::as_str).is_some_and(|h| h.ends_with("_backend.tools"))) {
                out.push(id.to_string());
            }
            for x in m.values() {
                out.extend(ai_ids(x));
            }
        }
        Value::Array(a) => a.iter().for_each(|x| out.extend(ai_ids(x))),
        _ => {}
    }
    out
}

type Driven = (bool, String, Vec<bool>, Map<String, Value>);

async fn drive(rig: &mut Rig) -> Result<Driven> {
    let rp = rig.page(1900, 1100, &[]).await?;
    // THE PASS AS IT GOES (diagnostics): every 30 s, over the page socket of the web host (the
    // CDP socket has one reader), the agent list's `tree`, and each AI agent's `status`
    let samples: Arc<Mutex<Vec<Value>>> = Arc::default();
    let (port, s2) = (rig.port, samples.clone());
    let sampler = tokio::spawn(async move {
        let t0 = std::time::Instant::now();
        loop {
            // NO EVENT: the fleet SAMPLE is taken on its period (the subject: a census over time)
            tokio::time::sleep(Duration::from_secs(30)).await;
            // the census is read as the page reads it: the agent list's `tree` over the page socket
            let tree = web_call(port, "canvas_root", "agents", json!({"type": "tree"}), 30.0).await.unwrap_or_else(|_| json!({}));
            let ais = ai_ids(&tree);
            let mut status = Map::new();
            for a in ais {
                let st = web_call(port, "canvas_root", &a, json!({"type": "status"}), 30.0).await.unwrap_or_else(|e| json!({"error": e.to_string()}));
                status.insert(a, st);
            }
            s2.lock().expect("samples").push(json!({"t": t0.elapsed().as_secs_f64().round(), "status": status}));
        }
    });
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let asked = ask(rig, &rp, 250, 300, ASK, total, quiet).await;
    sampler.abort();
    let (done, said) = asked?;
    rp.settled().await?; // the made panel's frame has loaded and drawn
    let mut clicked = Vec::new();
    for fn_ in FNS {
        clicked.push(click_button(&rp, fn_, 8.0).await?);
    }
    // every output settled (each is one short process): its value is read again at each change of the page
    let last = Mutex::new(Map::new());
    rp.until_fn(15.0, || async {
        let now = ui_values(&rp).await?;
        let done = !now.is_empty() && now.values().all(|v| v.as_str().is_some_and(|s| !s.is_empty() && s != "…"));
        *last.lock().expect("lock") = now;
        Ok(done)
    })
    .await?;
    let got = last.into_inner().expect("lock");
    rig.summary.insert("samples".into(), Value::Array(samples.lock().expect("samples").clone()));
    rig.close_page(rp).await?;
    Ok((done, said, clicked, got))
}

fn tail(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;
    rig.init(&[], &[(FOLDER.to_string(), exec_record())], false).await?;
    rig.panel("calc", "calc", [700, 60, 520, 300], &renderer(), "", PROGRAM, &panel_line()).await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (done, said, clicked, ui) = res?;

    let proj = rig.proj.clone();
    let (calc, tests) = (proj.join("calc.py"), proj.join("test_calc.py"));
    let mut r: Vec<(String, bool)> = vec![("calc_written".into(), calc.exists()), ("tests_written".into(), tests.exists())];
    let calc_written = r[0].1;
    let src = if r[1].1 { std::fs::read_to_string(&tests).unwrap_or_default() } else { String::new() };
    r.push(("tests_cover".into(), FNS.iter().all(|f| src.contains(f))));
    let (rc, out) = if r[1].1 { run(&proj, &["test_calc.py"], 120.0).await } else { (1, String::new()) };
    r.push(("own_tests_pass".into(), rc == 0));
    let mut hidden_out: Map<String, Value> = Map::new();
    for fn_ in FNS {
        let mut ok = calc_written;
        let qs = if ok { hidden(fn_) } else { Vec::new() };
        for q in qs {
            let (code, text) = run(&proj, &["calc.py", fn_, &q.to_string()], 30.0).await;
            let good = code == 0 && last_json(&text).is_some_and(|g| same(fn_, &g, &reference(fn_, &q)));
            let e = hidden_out.entry(fn_.to_string()).or_insert_with(|| json!([]));
            e.as_array_mut().expect("a list").push(json!(tail(text.trim(), 200)));
            ok = ok && good;
        }
        r.push((format!("hidden_{fn_}"), ok));
    }
    let mut ui_ok = Map::new();
    for fn_ in FNS {
        let parsed: Option<Value> = serde_json::from_str(ui.get(fn_).and_then(Value::as_str).unwrap_or("")).ok();
        ui_ok.insert(fn_.to_string(), json!(parsed.is_some_and(|g| same(fn_, &g, &reference(fn_, &ui_input(fn_))))));
    }
    r.push(("ui".into(), clicked.iter().all(|c| *c) && ui_ok.values().all(truthy)));
    let checks: Map<String, Value> = r.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    for (k, v) in [
        ("answer", json!(said)),
        ("pass_quiet", json!(done)),
        ("checks", Value::Object(checks)),
        ("clicked", json!(clicked)),
        ("ui", Value::Object(ui.clone())),
        ("ui_ok", Value::Object(ui_ok)),
        ("own_tests_out", json!(tail(&out, 1500))),
        ("hidden_out", Value::Object(hidden_out)),
    ] {
        rig.summary.insert(k.into(), v);
    }
    println!("ui: {}\nown tests rc={rc}", Value::Object(ui));
    let ok = r.iter().all(|(_, v)| *v);
    let marks: Vec<String> = r.iter().map(|(k, v)| format!("{k}={}", if *v { "✓" } else { "✗" })).collect();
    Ok(rig.finish(ok, &marks.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_ids_finds_backends_at_any_depth() {
        let t = json!({"id": "kernel", "handler_module": "kernel", "agents": [{"id": "a", "handler_module": "anthropic_backend.tools"}, {"id": "u", "agents": [{"id": "b", "handler_module": "ollama_backend.tools"}, {"id": "c", "handler_module": "files.tools"}]}]});
        assert_eq!(ai_ids(&t), ["a", "b"]);
        assert!(ai_ids(&json!({})).is_empty());
    }

    #[test]
    fn the_reference_answers() {
        assert_eq!(r_det(&hidden("det")[0]), json!(15_856_981_951_858_871_i64));
        assert_eq!(r_det(&hidden("det")[1]), json!(0));
        assert_eq!(r_det(&ui_input("det")), json!(5));
        assert_eq!(r_factor(360), json!([[2, 3], [3, 2], [5, 1]]));
        assert_eq!(r_factor(248_832_746_496), json!([[2, 10], [3, 5], [1_000_003, 1]]));
        assert_eq!(r_fib(&json!([100, 1_000_000_007])), json!(687_995_182));
        assert_eq!(r_gcd_lcm(&json!([4, 6, 8])), json!([2, 24]));
        assert_eq!(r_gcd_lcm(&hidden("gcd_lcm")[1]), json!([1_048_576, 1_269_935_930_081_280_i64]));
    }

    #[test]
    fn simpson_evaluates_the_python_expressions() {
        assert!((eval_at("-x*x", 3.0) + 9.0).abs() < 1e-12);
        assert!((eval_at("x**3*cos(x)+sqrt(x)", 0.0)).abs() < 1e-12);
        assert!((eval_at("exp(-x*x)", 0.0) - 1.0).abs() < 1e-12);
        assert!((r_simpson(&ui_input("simpson")) - 2.0).abs() < 1e-6);
        assert!((eval_at("-x**2", 3.0) + 9.0).abs() < 1e-12);
    }

    #[test]
    fn answers_are_compared_the_way_the_probe_did() {
        assert!(same("det", &json!(5), &json!(5.0)));
        assert!(same("simpson", &json!("2.0000001"), &json!(2.0)));
        assert!(!same("simpson", &Value::Null, &json!(2.0)));
        assert!(same("roots", &json!([1.00001, 2]), &json!([1.0, 2.0])));
        assert!(!same("roots", &json!([1.0]), &json!([1.0, 2.0])));
        assert_eq!(last_json("noise\n[1, 2]\n\n"), Some(json!([1, 2])));
        assert_eq!(last_json("  "), None);
        assert_eq!(last_json("not json"), None);
    }

    #[test]
    fn the_panel_names_every_button_and_its_input() {
        let h = panel_html();
        assert!(h.starts_with("<h3>calc</h3><div><button id=b_det>det</button> <code>[[2,1],[1,3]]</code> → <span id=out_det></span></div>"), "{h}");
        let js = renderer();
        assert!(js.contains(r#"const IN = {"det": "[[2,1],[1,3]]", "factor": "360", "simpson": "{\"f\":\"sin(x)\",\"a\":0,\"b\":3.141592653589793,\"n\":100}""#), "{js}");
        assert!(js.contains("ctx.agent.call({type: 'run', fn, input: IN[fn]})"));
        assert!(PROGRAM.contains(r#"fa.send("calc_exec", {"type": "run", "command": "python3", "args": ["calc.py","#));
        let rec = exec_record();
        let keys: Vec<&String> = rec.as_object().map(|m| m.keys().collect()).unwrap_or_default();
        assert_eq!(keys, ["id", "handler_module", "parent_id", "allowed", "cwd", "inherit_env"]);
        assert_eq!(panel_line()["can"]["calc_exec"]["call"], json!(["run"]));
    }
}
