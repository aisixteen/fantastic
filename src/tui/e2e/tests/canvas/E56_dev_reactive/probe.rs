//! E56 dev_reactive — the reactive check on a hand-wired reference surface (no model).

use fantastic_e2e::browser::dev_surface::{build_argv, exec_record, reactive_check, run_argv, write_project};
use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::host::free_port;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "dev_reactive", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// Python's `json.dumps` of one string (ASCII-escaped).
fn dumps_str(s: &str) -> String {
    fantastic_e2e::value::json_ascii(&Value::String(s.to_string()))
}

/// Python's `json.dumps` of a list of strings (`", "` between items).
fn dumps_list(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| dumps_str(s)).collect::<Vec<_>>().join(", "))
}

/// The lines every panel's program holds: it calls `dev` AS itself (a renderer reaches
/// only its own agent).
fn dev_line() -> Value {
    json!({"can": {"dev": {"call": ["start", "stop", "status", "watch", "reflect"]}}})
}

/// The verbs `dev`'s events arrive as, once a panel's program watches it.
const VERBS: &str = "progress: {doc: \"A line `dev` printed (its event).\", schema: {type: object}}
job_done: {doc: \"A `dev` job ended (its event).\", schema: {type: object}}";

/// EVERY panel's program: `attach` watches `dev` (its events come back as `progress` /
/// `job_done` and are emitted to the renderer); `build`, `run` and `stop` call `dev` as
/// this agent.
fn program(port: u16) -> String {
    let (build, run) = (build_argv(), run_argv(port));
    format!(
        "import fantastic_agent as fa

BUILD = {}
RUN = {}
attached = []


def attach(p):
    if not attached:
        attached.append(fa.send(\"dev\", {{\"type\": \"watch\", \"watcher\": fa.SELF_ID}}))
    return {{\"attached\": True}}


def build(p):
    return fa.send(\"dev\", {{\"type\": \"start\", \"command\": BUILD[0], \"args\": BUILD[1:]}})


def run(p):
    return fa.send(\"dev\", {{\"type\": \"start\", \"command\": RUN[0], \"args\": RUN[1:]}})


def stop(p):
    return fa.send(\"dev\", {{\"type\": \"stop\", \"job_id\": p.get(\"job_id\")}})


def relay(p):
    fa.emit(p)


fa.serve({{\"progress\": relay, \"job_done\": relay}}, web={{\"attach\": attach, \"build\": build, \"run\": run, \"stop\": stop}})
",
        dumps_list(&build),
        dumps_list(&run)
    )
}

/// The controls: Build, Run, Stop through its own agent; the others told over the page bus.
const CONTROLS: &str = r#"export function mount(ctx) {
  ctx.body.innerHTML = '<h3>Controls</h3><button id="b">Build</button> <button id="r">Run</button> <button id="s">Stop</button>';
  const $ = (id) => ctx.root.getElementById(id);
  let runJob = null;
  ctx.agent.call({type: 'attach'});
  $('b').onclick = async () => { const r = await ctx.agent.call({type: 'build'}); ctx.bus.post('buildlog', {type: 'job', job_id: r && r.job_id}); ctx.bus.post('status', {type: 'state', s: 'building'}); };
  $('r').onclick = async () => { const r = await ctx.agent.call({type: 'run'}); runJob = r && r.job_id; ctx.bus.post('runlog', {type: 'job', job_id: runJob}); ctx.bus.post('status', {type: 'state', s: 'running', job: runJob}); };
  $('s').onclick = async () => { if (runJob !== null) await ctx.agent.call({type: 'stop', job_id: runJob}); };
  // the app is shown the moment the server says it listens — not on a guessed delay
  return ctx.agent.on((ev) => { if (ev && ev.type === 'progress' && ev.job_id === runJob && /^Serving HTTP/.test(ev.line)) ctx.bus.post('app', {type: 'reload'}); });
}
"#;

/// A log: each job's lines kept as they come (a job's first line can land before the
/// controls name the job to this panel).
fn log(id: &str, title: &str) -> String {
    format!(
        r#"export function mount(ctx) {{
  ctx.body.innerHTML = '<h3>{title}</h3><pre id="l"></pre>';
  let job = null; const lines = {{}};
  const show = () => {{ ctx.root.getElementById('l').textContent = job === null ? '' : (lines[job] || ''); }};
  ctx.agent.call({{type: 'attach'}});
  const offBus = ctx.bus.on('{id}', (p) => {{ if (p && p.type === 'job') {{ job = p.job_id; show(); }} }});
  const offAgent = ctx.agent.on((ev) => {{ if (!ev || ev.job_id === undefined) return; const k = ev.job_id;
    if (ev.type === 'progress') lines[k] = (lines[k] || '') + ev.line + '\n'; else if (ev.type === 'job_done') lines[k] = (lines[k] || '') + '[exit ' + ev.exit_code + ']\n'; else return;
    if (k === job) show(); }});
  return () => {{ offBus(); offAgent(); }};
}}
"#
    )
}

/// The status: the run's OWN job (a build's events can land after the run started — its
/// exit, late on Windows, read as the run stopping).
const STATUS: &str = r#"export function mount(ctx) {
  ctx.body.innerHTML = '<h3>Status</h3><p id="s">idle</p>';
  const s = () => ctx.root.getElementById('s');
  let run = null;
  ctx.agent.call({type: 'attach'});
  const offBus = ctx.bus.on('status', (p) => { if (p && p.type === 'state') { s().textContent = p.s; if (p.job !== undefined) run = p.job; } });
  const offAgent = ctx.agent.on((ev) => { if (!ev) return;
    if (ev.type === 'progress' && /^built:/.test(ev.line) && ev.job_id !== run && s().textContent !== 'running') s().textContent = 'built';
    if (ev.type === 'job_done' && ev.job_id === run && s().textContent === 'running') s().textContent = 'stopped'; });
  return () => { offBus(); offAgent(); };
}
"#;

/// The app: the served page, reloaded when the controls say it listens.
fn app(port: u16) -> String {
    format!(
        r#"export function mount(ctx) {{
  ctx.body.innerHTML = '<h3>App</h3><iframe id="f" style="width:100%;height:120px" src="about:blank"></iframe>';
  return ctx.bus.on('app', (p) => {{ if (p && p.type === 'reload') ctx.root.getElementById('f').src = 'http://127.0.0.1:{port}/?' + Date.now(); }});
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

/// Every panel's frame body holds its renderer's view.
const DRAWN: &str = "[...document.querySelectorAll('.agent-frame .frame-body')].filter(b=>b.shadowRoot && b.shadowRoot.querySelector('h3')).length >= 5";

async fn drive(rig: &mut Rig, port: u16) -> Result<Map<String, Value>> {
    let rp = rig.page(1900, 1100, &[]).await?;
    rp.until(DRAWN, 20.0).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let r = reactive_check(&rp, &rig.proj, port).await?;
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
        assert!(s[1].js.contains("ctx.bus.on('buildlog',") && s[1].js.contains("+ '\\n'"));
        assert!(s[4].js.contains("127.0.0.1:4321/?"));
        let prog = program(4321);
        assert!(prog.contains("\"type\": \"start\", \"command\": BUILD[0]") && prog.contains("\"watcher\": fa.SELF_ID"));
        assert!(prog.contains("RUN = [") && prog.contains(", \"-u\", \"serve.py\", \"4321\"]"));
        assert_eq!(dev_line()["can"]["dev"]["call"][0], "start");
        assert_eq!(dumps_list(&["a".into(), "b".into()]), r#"["a", "b"]"#);
    }
}
