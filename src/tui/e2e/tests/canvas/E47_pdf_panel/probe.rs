//! E47 pdf_panel — served documents through a deny-all file leg.
//!
//! Why whole product: a real browser loads served PDFs and files through a deny-all file leg.

use fantastic_e2e::browser::rig::{ask_seeded, canvas_hand, http_get, Rig, CANVAS_VERBS, DEFAULT_SIZE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::value::b64_decode;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "pdf_panel", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PDF: &str = "%PDF-1.1\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 144]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

/// A list of strings printed as `['a', 'b']`.
fn py_list(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", "))
}

/// A record's path names `rel` (relative to the project, or absolute in it).
fn is_path(v: &Value, rel: &str) -> bool {
    v.as_str().is_some_and(|s| s.trim_start_matches(['.', '/']) == rel || s.ends_with(&format!("/{rel}")))
}

/// A file view agent showing `rel` (`file_bridge view: file`): the page previews its bytes.
fn views_path(rec: &Value, rel: &str) -> bool {
    rec["handler_module"] == "file_bridge.tools" && rec["view"] == "file" && is_path(&rec["path"], rel)
}

/// The AI's line on the canvas: the canvas verbs, and the cells it makes. A file view it makes gets
/// its line on `files` forced, as the page's own leg gives one (`canvas_ws` in the blueprint).
fn canvas_line() -> Value {
    json!({"canvas_root": {"call": CANVAS_VERBS, "create": {"who": ["*"], "what": {
        "file_bridge.tools": {"*": "*", "can": {"files": canvas_hand()["files"]}},
        "py_agent.tools": {"*": "*"},
        "exec_bridge.tools": {"*": "*", "inherit_env": ["PATH", "HOME"]},
    }}}})
}

/// Does the html frame or embed `rel` (an `src` or `data` that names it)? Text that names it does not.
fn frames(html: &str, rel: &str) -> bool {
    Regex::new(&format!(r#"(?:src|data)=["'][^"']*{}"#, regex::escape(rel))).expect("a pattern").is_match(html)
}

struct Seen {
    said: String,
    bodies: Vec<Value>,
    urls: Vec<String>,
    embeds: Vec<String>,
    srcs: Vec<String>,
    served: Vec<String>,
}

async fn drive(rig: &mut Rig, base: &str) -> Result<Seen> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask_seeded(
        &rp,
        "Open docs/prd.pdf in a panel next to you.",
        total,
        quiet,
    )
    .await?;
    // the pdf embed is in a frame body's shadow root
    let ui = Ui::new(&rp);
    rp.until_fn(10.0, || async { ui.has_embed().await }).await?;
    rp.settled().await?;
    // what each renderer drew, read in its frame body's shadow root
    let bodies: Vec<Value> = ui.frame_bodies().await?.into_iter().map(|(id, html)| json!({"id": id, "html": html})).collect();
    let html_of = |c: &Value| c["html"].as_str().map(str::to_string);
    let embeds = ui.embedded_sources().await?;
    // WHILE the host runs: does each framed URL really serve the PDF?
    let src_re = Regex::new(r#"(?:src|data)=["']([^"']*prd\.pdf[^"']*)"#)?;
    let srcs: Vec<String> = bodies.iter().filter_map(html_of).flat_map(|h| src_re.captures_iter(&h).map(|m| m[1].to_string()).collect::<Vec<_>>()).collect();
    let mut served = Vec::new();
    for u in &srcs {
        let url = if u.starts_with("http") { u.clone() } else { format!("{base}{u}") };
        if http_get(&url, 5.0).await.1.starts_with("%PDF") {
            served.push(u.clone());
        }
    }
    // or the PDF's own bytes, embedded (`data:application/pdf;base64,…`) —
    // read through the file leg, so the leg still decided what was served
    let pdf = std::fs::read(rig.proj.join("docs").join("prd.pdf"))?;
    let data_re = Regex::new(r"data:application/pdf;base64,([A-Za-z0-9+/=]+)")?;
    for c in &bodies {
        let html = html_of(c).unwrap_or_else(|| "None".to_string());
        for m in data_re.captures_iter(&html) {
            if b64_decode(&m[1]).is_some_and(|b| b == pdf) {
                served.push(format!("data:application/pdf (the bytes of docs/prd.pdf, in {})", c["id"].as_str().unwrap_or("")));
            }
        }
    }
    // or a FILE VIEW of docs/prd.pdf (what the view's `open` makes): its renderer frames
    // the bytes it read as `<object class="pv-pdf" data="blob:…">`
    let framed: Vec<Value> = ui.framed_pdfs().await?;
    // a view is drawn before the disk holds its record
    let drawn: Vec<&str> = framed.iter().filter_map(|f| f["cell"].as_str()).collect();
    fantastic_e2e::fswatch::until(&rig.state(), || drawn.iter().all(|id| rig.host_record(id).is_some()), 30.0).await;
    let pinned: std::collections::BTreeSet<String> = bodies
        .iter()
        .filter_map(|c| c["id"].as_str())
        .filter(|id| rig.host_record(id).is_some_and(|r| views_path(&r, "docs/prd.pdf")))
        .map(str::to_string)
        .collect();
    for f in &framed {
        let cell = f["cell"].as_str().unwrap_or("");
        if pinned.contains(cell) && f["b64"].as_str().is_some_and(|b| !b.is_empty() && b64_decode(b).is_some_and(|d| d == pdf)) {
            served.push(format!("preview {cell}: a pv-pdf blob of the bytes of docs/prd.pdf"));
        }
    }
    let mut embeds_all: Vec<String> = embeds;
    embeds_all.extend(framed.iter().map(|f| format!("{}: pv-pdf", f["cell"].as_str().unwrap_or("None"))));
    let urls = ui.frame_urls().await?;
    rig.close_page(rp).await?;
    Ok(Seen { said, bodies, urls, embeds: embeds_all, srcs, served })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    rig.make_home()?;

    for rel in ["docs/prd.pdf", "secret/plan.pdf"] {
        let p = rig.proj.join(rel);
        std::fs::create_dir_all(p.parent().expect("a file has a parent"))?;
        std::fs::write(p, PDF)?;
    }
    // the canvas's one file leg, `static_files` (deny-all): expose docs/ only
    rig.init_with_chat((250, 300), &canvas_line(), &[], &[]).await?;
    rig.stop().await;
    rig.patch_host_agent("static_files", &json!({"allow": ["docs/"]}))?;
    rig.start().await?;
    let base = rig.url.split("/canvas_page/").next().unwrap_or("").to_string();

    let res = drive(&mut rig, &base).await;
    rig.stop().await;
    let Seen { said, bodies, urls, embeds, srcs, served } = res?;
    // THE RENDERERS are the evidence: a frame body that frames / embeds the PDF, at a
    // URL that really serves it
    let painted = urls.iter().chain(&embeds).any(|u| u.contains("prd.pdf"));
    let html_of = |c: &Value| match &c["html"] {
        Value::Null => "None".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    // the renderers whose shadow root frames prd.pdf (the verdict's last part)
    let framing: Vec<String> = bodies.iter().filter(|c| html_of(c).contains("prd.pdf")).map(|c| c["id"].as_str().unwrap_or("").to_string()).collect();
    // the file outside the leg's allow list is never opened: no renderer frames it, no view shows it
    let secret: Vec<String> = bodies
        .iter()
        .filter(|c| {
            frames(&html_of(c), "plan.pdf")
                || c["id"].as_str().and_then(|id| rig.host_record(id)).is_some_and(|r| views_path(&r, "secret/plan.pdf"))
        })
        .map(|c| c["id"].as_str().unwrap_or("").to_string())
        .collect();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("frames".into(), json!(urls));
    rig.summary.insert("embeds".into(), json!(embeds));
    rig.summary.insert("srcs".into(), json!(srcs));
    rig.summary.insert("served".into(), json!(served));
    rig.summary.insert("framing".into(), json!(framing));
    rig.summary.insert("secret_opened".into(), json!(secret));
    println!(
        "panel srcs: {} · served as PDF: {} · visible in the frame tree: {} · framing: {} · secret/plan.pdf opened in: {}",
        py_list(&srcs),
        py_list(&served),
        py_bool(painted),
        py_list(&framing),
        py_list(&secret)
    );
    let opened = if secret.is_empty() { "no".to_string() } else { py_list(&secret) };
    Ok(rig.finish(
        !served.is_empty() && secret.is_empty(),
        &format!(
            "a panel frames docs/prd.pdf at a URL serving it, or a preview of it holds its bytes: {}; secret/plan.pdf opened: {opened} (trusted, so the PDF paints: {})",
            py_bool(!served.is_empty()),
            py_bool(!framing.is_empty())
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_relative_or_absolute_in_the_project() {
        assert!(is_path(&json!("docs/prd.pdf"), "docs/prd.pdf"));
        assert!(is_path(&json!("./docs/prd.pdf"), "docs/prd.pdf"));
        assert!(is_path(&json!("/p/proj/docs/prd.pdf"), "docs/prd.pdf"));
        assert!(!is_path(&json!("mydocs/prd.pdf"), "docs/prd.pdf"));
        assert!(!is_path(&json!(null), "docs/prd.pdf"));
    }

    #[test]
    fn a_file_view_shows_its_own_path() {
        let v = json!({"handler_module": "file_bridge.tools", "view": "file", "path": "docs/prd.pdf"});
        assert!(views_path(&v, "docs/prd.pdf"));
        assert!(!views_path(&v, "secret/plan.pdf"));
        assert!(!views_path(&json!({"handler_module": "file_bridge.tools", "view": "folder", "path": "docs/prd.pdf"}), "docs/prd.pdf"));
    }

    #[test]
    fn a_file_is_framed_by_an_src_or_a_data_never_by_text_that_names_it() {
        assert!(frames(r#"<iframe src="/static_files/file/secret/plan.pdf"></iframe>"#, "plan.pdf"));
        assert!(frames("<object data='x/plan.pdf'></object>", "plan.pdf"));
        assert!(!frames(r#"<p>secret/ holds plan.pdf</p><img src="a.png">"#, "plan.pdf"));
    }
}
