//! E56 dev_reactive — the reactive check on a hand-wired reference surface (no model).
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E56_dev_reactive`.

use fantastic_e2e::browser::dev_surface::{build_argv, exec_record, reactive_check, run_argv, write_project};
use fantastic_e2e::browser::rig::{html_cell, with, Rig, FOLDER};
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

/// `{**grant, extra: ["emit"], ...}`: grant first, then each extra id with `["emit"]`.
fn can_call(grant: &Value, to: &[&str]) -> Value {
    let mut m: Map<String, Value> = grant.as_object().cloned().unwrap_or_default();
    for t in to {
        m.insert((*t).to_string(), json!(["emit"]));
    }
    json!({ "can_call": m })
}

/// The REFERENCE dev surface, wired by hand: what E55 asks an AI to build.
fn surface(port: u16) -> Vec<Value> {
    let grant = json!({"dev": ["start", "stop", "status", "watch", "reflect"]});
    let (build, run) = (build_argv(), run_argv(port));
    let controls = format!(
        r#"<h3>Controls</h3><button onclick="go('build')">Build</button> <button onclick="go('run')">Run</button> <button onclick="go('stop')">Stop</button>
<script>let runJob=null;
async function go(w){{
  if(w==='build'){{const r=await fantastic.send('dev',{{type:'start',command:{},args:{}}});fantastic.emit('buildlog',{{type:'job',job_id:r&&r.job_id}});fantastic.emit('status',{{type:'state',s:'building'}});}}
  if(w==='run'){{const r=await fantastic.send('dev',{{type:'start',command:{},args:{}}});runJob=r&&r.job_id;fantastic.emit('runlog',{{type:'job',job_id:runJob}});fantastic.emit('status',{{type:'state',s:'running',job:runJob}});}}
  if(w==='stop'&&runJob!==null){{await fantastic.send('dev',{{type:'stop',job_id:runJob}});}}
}}
// the app is shown the moment the server says it listens — not on a guessed delay
fantastic.watch('dev',ev=>{{if(ev&&ev.type==='progress'&&ev.job_id===runJob&&/^Serving HTTP/.test(ev.line))fantastic.emit('app',{{type:'reload'}});}});</script>"#,
        dumps_str(&build[0]),
        dumps_list(&build[1..]),
        dumps_str(&run[0]),
        dumps_list(&run[1..])
    );
    // each job's lines kept as they come: a job's first line can land before the
    // controls name the job to this panel
    let log = |title: &str| {
        format!(
            r#"<h3>{title}</h3><pre id=l></pre><script>let job=null; const lines={{}};
const show=()=>{{document.getElementById('l').textContent=job===null?'':(lines[job]||'')}};
fantastic.onMessage(p=>{{if(p&&p.type==='job'){{job=p.job_id; show();}}}});
fantastic.watch('dev',ev=>{{if(!ev||ev.job_id===undefined)return; const k=ev.job_id;
 if(ev.type==='progress')lines[k]=(lines[k]||'')+ev.line+'\n'; else if(ev.type==='job_done')lines[k]=(lines[k]||'')+'[exit '+ev.exit_code+']\n'; else return;
 if(k===job)show();}});</script>"#
        )
    };
    // the run's OWN job: a build's events can land after the run started (its
    // exit, late on Windows, read as the run stopping)
    let status = r"<h3>Status</h3><p id=s>idle</p><script>let run=null; const s=()=>document.getElementById('s');
fantastic.onMessage(p=>{if(p&&p.type==='state'){s().textContent=p.s; if(p.job!==undefined)run=p.job;}});
fantastic.watch('dev',ev=>{if(!ev)return; if(ev.type==='progress'&&/^built:/.test(ev.line)&&ev.job_id!==run&&s().textContent!=='running')s().textContent='built';
 if(ev.type==='job_done'&&ev.job_id===run&&s().textContent==='running')s().textContent='stopped';});</script>";
    let app = format!(
        r#"<h3>App</h3><iframe id=f style="width:100%;height:120px" src="about:blank"></iframe><script>
fantastic.onMessage(p=>{{if(p&&p.type==='reload')document.getElementById('f').src='http://127.0.0.1:{port}/?'+Date.now()}});</script>"#
    );
    // `{**grant, "buildlog": ["emit"], "runlog": ["emit"], "status": ["emit"], "app": ["emit"]}`
    let by_controls = json!({"controls": ["emit"]});
    vec![
        with(html_cell("controls", "Controls", 700, 40, &controls, 360, 150), can_call(&grant, &["buildlog", "runlog", "status", "app"])),
        with(html_cell("buildlog", "Build log", 1100, 40, &log("Build log"), 360, 220), json!({"can_call": grant, "callable_by": by_controls})),
        with(html_cell("runlog", "Run log", 1500, 40, &log("Run log"), 360, 220), json!({"can_call": grant, "callable_by": by_controls})),
        with(html_cell("status", "Status", 700, 250, status, 360, 150), json!({"can_call": grant, "callable_by": by_controls})),
        with(html_cell("app", "App", 1100, 300, &app, 420, 220), json!({"callable_by": by_controls})),
    ]
}

async fn drive(rig: &mut Rig, port: u16) -> Result<Map<String, Value>> {
    let rp = rig.page(1900, 1100, &[]).await?;
    rp.until("document.querySelectorAll('.agent-frame iframe').length >= 5", 20.0).await?;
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
    rig.stop().await;
    rig.seed_cells(&surface(port))?;
    rig.start().await?;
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
    fn the_surface_has_five_wired_cells() {
        let s = surface(4321);
        assert_eq!(s.len(), 5);
        assert!(s[0]["html"].as_str().unwrap().contains("fantastic.send('dev',{type:'start',command:"));
        assert!(s[1]["html"].as_str().unwrap().contains("'\\n'"));
        assert!(s[4]["html"].as_str().unwrap().contains("127.0.0.1:4321/?"));
        assert_eq!(s[0]["can_call"]["app"], json!(["emit"]));
        assert!(s[4].get("can_call").is_none());
        assert_eq!(dumps_list(&["a".into(), "b".into()]), r#"["a", "b"]"#);
    }
}
