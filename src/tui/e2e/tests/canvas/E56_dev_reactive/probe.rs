//! E56 dev_reactive — the reactive check on a hand-wired reference surface (no model).
//!
//! Why whole product: a hand-wired surface of panels drives an exec agent and reacts to its job events in a real browser, with no model.

use fantastic_e2e::browser::dev_surface::{build_argv, exec_record, run_argv, write_project};
use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::host::free_port;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "dev_reactive", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// One string as a JSON literal (ASCII-escaped).
fn dumps_str(s: &str) -> String {
    fantastic_e2e::value::json_ascii(&Value::String(s.to_string()))
}

/// A list of strings as a JSON literal (`", "` between items).
fn dumps_list(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| dumps_str(s)).collect::<Vec<_>>().join(", "))
}

/// The lines every panel's program holds: it calls `dev` AS itself (a renderer reaches
/// only its own agent). No `watch`: a job's end comes back as a message to its starter.
fn dev_line() -> Value {
    json!({"can": {"dev": {"call": ["start", "stop", "tail", "status", "reflect"]}}})
}

/// The verbs the page calls (`build`, `run`, `stop`) and the one a job's exit arrives as
/// (#839): `send`, the starter's own message `[exec job N ended] {…}`.
const VERBS: &str = "build: {doc: \"Starts the build job on dev. Returns dev's start ack.\", schema: {type: object, properties: {}, additionalProperties: false}}\n\
run: {doc: \"Starts the app server job on dev. Returns dev's start ack.\", schema: {type: object, properties: {}, additionalProperties: false}}\n\
stop: {doc: \"Stops a job on dev.\", schema: {type: object, properties: {job_id: {type: integer}}, additionalProperties: false}}\n\
send: {doc: \"A job this agent started ended (exec's message to its starter).\", schema: {type: object}}\n";

/// EVERY panel's program: `build`, `run` and `stop` call `dev` as this agent (`start` acks
/// with the job id); the job's exit comes back later as ONE `send` message to this agent
/// (`[exec job N ended] {job_id, status, exit_code, lines}`), which `ended` emits to the
/// renderer as `job_done` with the lines `tail` reads from the job's log. Nothing watches and nothing polls.
fn program(port: u16) -> String {
    let (build, run) = (build_argv(), run_argv(port));
    format!(
        "import json
import fantastic_agent as fa

BUILD = {}
RUN = {}


def build(p):
    return fa.send(\"dev\", {{\"type\": \"start\", \"command\": BUILD[0], \"args\": BUILD[1:]}})


def run(p):
    return fa.send(\"dev\", {{\"type\": \"start\", \"command\": RUN[0], \"args\": RUN[1:]}})


def stop(p):
    return fa.send(\"dev\", {{\"type\": \"stop\", \"job_id\": p.get(\"job_id\")}})


def ended(p):
    text = p.get(\"text\", \"\")
    r = json.loads(text[text.index(\"{{\"):])
    t = fa.send(\"dev\", {{\"type\": \"tail\", \"job_id\": r[\"job_id\"], \"lines\": 200}})
    fa.emit({{\"type\": \"job_done\", \"job_id\": r[\"job_id\"], \"exit_code\": r.get(\"exit_code\"), \"lines\": [l[\"line\"] for l in t.get(\"lines\", [])]}})
    return {{\"ok\": True}}


fa.serve({{\"send\": ended, \"build\": build, \"run\": run, \"stop\": stop}})
",
        dumps_list(&build),
        dumps_list(&run)
    )
}

/// The controls: Build, Run, Stop through its own agent; the others told over the page bus.
/// A job's `job_done` (its exit message, with its last lines) is routed to the log of that job.
const CONTROLS: &str = r#"export function mount(ctx) {
  ctx.body.innerHTML = '<h3>Controls</h3>';
  const button = (label) => { const e = ctx.body.ownerDocument.createElement('button'); e.textContent = label; ctx.body.append(e, ' '); return e; };
  const [build, run, stop] = [button('Build'), button('Run'), button('Stop')];
  let buildJob = null; let runJob = null; let running = false;
  build.onclick = async () => { const r = await ctx.agent.call({type: 'build'}); buildJob = r && r.job_id; ctx.bus.post('buildlog', {type: 'job', job_id: buildJob}); ctx.bus.post('status', {type: 'state', s: 'building'}); };
  run.onclick = async () => { const r = await ctx.agent.call({type: 'run'}); runJob = r && r.job_id; running = true; ctx.bus.post('runlog', {type: 'job', job_id: runJob}); ctx.bus.post('status', {type: 'state', s: 'running', job: runJob}); ctx.bus.post('app', {type: 'reload'}); };
  stop.onclick = async () => { if (runJob !== null) await ctx.agent.call({type: 'stop', job_id: runJob}); };
  return ctx.agent.on((ev) => { if (!ev || ev.type !== 'job_done') return;
    // a short job can end before its starting call has answered: every log keeps every job's exit by id
    ctx.bus.post('buildlog', {...ev, type: 'done'}); ctx.bus.post('runlog', {...ev, type: 'done'});
    if (ev.job_id === buildJob && !running) ctx.bus.post('status', {type: 'state', s: 'built'});
    if (ev.job_id === runJob) { running = false; ctx.bus.post('status', {type: 'state', s: 'stopped'}); } });
}
"#;

/// A log: each job's lines kept as its exit message brings them (the exit can land before
/// the controls name the job to this panel).
fn log(id: &str, title: &str) -> String {
    format!(
        r#"export function mount(ctx) {{
  ctx.body.innerHTML = '<h3>{title}</h3>';
  const out = ctx.body.ownerDocument.createElement('pre'); ctx.body.append(out);
  let job = null; const lines = {{}};
  const show = () => {{ out.textContent = job === null ? '' : (lines[job] || ''); }};
  return ctx.bus.on('{id}', (p) => {{ if (!p) return;
    if (p.type === 'job') {{ job = p.job_id; show(); }}
    else if (p.type === 'done') {{ lines[p.job_id] = p.lines.map((l) => l + '\n').join('') + '[exit ' + p.exit_code + ']\n'; if (p.job_id === job) show(); }} }});
}}
"#
    )
}

/// The status: what the controls say over the bus.
const STATUS: &str = r#"export function mount(ctx) {
  ctx.body.innerHTML = '<h3>Status</h3>';
  const line = ctx.body.ownerDocument.createElement('p'); line.textContent = 'idle'; ctx.body.append(line);
  return ctx.bus.on('status', (p) => { if (p && p.type === 'state') line.textContent = p.s; });
}
"#;

/// The app: the served page, reloaded when the controls say Run was clicked.
fn app(port: u16) -> String {
    format!(
        r#"export function mount(ctx) {{
  ctx.body.innerHTML = '<h3>App</h3>';
  const frame = ctx.body.ownerDocument.createElement('iframe'); frame.style.cssText = 'width:100%;height:120px'; frame.src = 'about:blank'; ctx.body.append(frame);
  // the server starts after `dev run` has answered: ask until it answers, then load the frame
  return ctx.bus.on('app', async (p) => {{ if (p && p.type === 'reload') {{
    const url = 'http://127.0.0.1:{port}/';
    for (let end = Date.now() + 15000; Date.now() < end; ) {{
      try {{ await fetch(url, {{mode: 'no-cors', cache: 'no-store'}}); break; }} catch (e) {{ await new Promise((r) => setTimeout(r, 100)); }}
    }}
    frame.src = url + '?' + Date.now(); }} }});
}}
"#
    )
}

/// One reference panel: id (also its bundle's name), display name, rect, renderer.
struct Panel {
    id: &'static str,
    name: &'static str,
    rect: [i64; 4],
    js: String,
}

/// The REFERENCE dev surface, wired by hand: what E55 asks an AI to build.
fn surface(port: u16) -> Vec<Panel> {
    vec![
        Panel { id: "controls", name: "Controls", rect: [700, 40, 360, 150], js: CONTROLS.to_string() },
        Panel { id: "buildlog", name: "Build log", rect: [1100, 40, 360, 220], js: log("buildlog", "Build log") },
        Panel { id: "runlog", name: "Run log", rect: [1500, 40, 360, 220], js: log("runlog", "Run log") },
        Panel { id: "status", name: "Status", rect: [700, 250, 360, 150], js: STATUS.to_string() },
        Panel { id: "app", name: "App", rect: [1100, 300, 420, 220], js: app(port) },
    ]
}

/// The ids of the five panels the surface places.
const PANELS: [&str; 5] = ["controls", "buildlog", "runlog", "status", "app"];

async fn drive(rig: &mut Rig, port: u16) -> Result<Map<String, Value>> {
    let rp = rig.page(1900, 1100, &[]).await?;
    let ui = Ui::new(&rp);
    // which frames the canvas holds is page state (the debug hook); that each drew its view is read on the screen
    ui.hooked(30.0).await?;
    ui.expect("the five panels are frames of the canvas", 20.0, || async { Ok(ui.state().await.is_ok_and(|s| PANELS.iter().all(|p| s.frames.iter().any(|f| f == p)))) }).await?;
    ui.expect("every panel drew its view", 20.0, || ui.headings_drawn(5)).await?;
    let r = ui.reactive_check(&rig.proj, port).await?;
    rig.close_page(rp).await?;
    Ok(r)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let port = free_port()?;
    write_project(&rig.proj, "Hello v1")?;
    rig.init(&[], &[(FOLDER.to_string(), exec_record(port))], false).await?;
    let prog = program(port);
    for p in surface(port) {
        let mut extra = dev_line();
        extra["display_name"] = json!(p.name);
        let bundle = format!("e56_{}", p.id);
        rig.panel(p.id, &bundle, p.rect, &p.js, VERBS, &prog, &extra).await?;
    }
    let res = drive(&mut rig, port).await;
    rig.stop().await;
    let checks = res?;
    rig.summary.insert("checks".into(), Value::Object(checks.clone()));
    println!("reactive checks: {}", Value::Object(checks.clone()));
    let ok = checks.values().all(fantastic_e2e::value::truthy);
    let marks: Vec<String> = checks.iter().map(|(k, v)| format!("{k}={}", if fantastic_e2e::value::truthy(v) { "✓" } else { "✗" })).collect();
    Ok(rig.finish(ok, &marks.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_surface_has_five_wired_panels() {
        let s = surface(4321);
        assert_eq!(s.len(), 5);
        assert!(s[0].js.contains("ctx.agent.call({type: 'build'})") && s[0].js.contains("ctx.bus.post('app', {type: 'reload'})"));
        assert!(s[1].js.contains("ctx.bus.on('buildlog',") && s[1].js.contains("'\\n'"));
        assert!(s[4].js.contains("127.0.0.1:4321/'") && s[4].js.contains("url + '?'"));
        let prog = program(4321);
        assert!(prog.contains("\"type\": \"start\", \"command\": BUILD[0]") && !prog.contains("watch"));
        assert!(prog.contains("fa.serve({\"send\": ended, \"build\": build, \"run\": run, \"stop\": stop})"));
        assert!(["build:", "run:", "stop:", "send:"].iter().all(|v| VERBS.contains(v)));
        assert!(prog.contains("RUN = [") && prog.contains(", \"-u\", \"serve.py\", \"4321\"]"));
        assert_eq!(dev_line()["can"]["dev"]["call"][0], "start");
        assert_eq!(dumps_list(&["a".into(), "b".into()]), r#"["a", "b"]"#);
    }
}
