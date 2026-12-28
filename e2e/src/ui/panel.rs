//! THE PANELS in the driver (#921): what an agent's renderer or an embedded page draws inside
//! a frame body, read and driven as a person sees it. A panel is the shadow root of a frame's
//! body (a renderer draws there; its text is `body.innerText`), or an embedded `<iframe>`
//! (a dev server's app, a PDF), read through CDP as frames. The CONTENT of a panel is what an
//! agent wrote (a calculator, a clip, a status line): the driver reads it by what it is (inputs,
//! buttons, an element the panel's author named by id), never by the page's own markup.

use std::time::Duration;

use regex::Regex;
use serde_json::{json, Map, Value};

use super::{strings, AgentsList, Cell, Part, Sidebar, Ui, Q};
use crate::cdp::Page;

// A PANEL is an agent's renderer, drawn in the shadow root of its frame's body (one page,
// no iframes of the canvas's own). A renderer may still embed an `<iframe src>` (a dev
// server's app, a PDF): those are read through CDP, as frames.
/// Every child FRAME of the page (an `<iframe>` a renderer embeds) — the canvas page itself
/// (the top frame) is left out. Each is its `frame` object.
async fn frames(pg: &Page) -> crate::Result<Vec<Value>> {
    fn walk(n: &Value, top: bool, out: &mut Vec<Value>) {
        if !top {
            out.push(n.get("frame").cloned().unwrap_or_else(|| json!({})));
        }
        for c in n["childFrames"].as_array().into_iter().flatten() {
            walk(c, false, out);
        }
    }
    let tree = pg.cdp("Page.getFrameTree", json!({})).await?;
    let mut out = Vec::new();
    walk(&tree["frameTree"], true, &mut out);
    Ok(out)
}

/// `expr` in every OUT-OF-PROCESS frame: an embedded page of another origin (a dev server
/// on its own port) runs in its own process, absent from the page's frame tree.
async fn oopif_eval(pg: &Page, expr: &str, url_has: Option<&str>) -> crate::Result<Vec<Value>> {
    let mut vals = Vec::new();
    let t = Duration::from_secs(15);
    let targets = pg.call("Target.getTargets", json!({}), None, t).await?;
    for ti in targets["targetInfos"].as_array().into_iter().flatten() {
        if ti["type"] != "iframe"
            || url_has.is_some_and(|u| !ti["url"].as_str().unwrap_or("").contains(u))
        {
            continue;
        }
        let one = async {
            let a = pg
                .call(
                    "Target.attachToTarget",
                    json!({"targetId": ti["targetId"], "flatten": true}),
                    None,
                    t,
                )
                .await?;
            let sid = a["sessionId"].as_str().ok_or("no session")?.to_string();
            let r = pg
                .call(
                    "Runtime.evaluate",
                    json!({"expression": expr, "returnByValue": true}),
                    Some(&sid),
                    t,
                )
                .await?;
            crate::Result::Ok(r["result"]["value"].clone())
        };
        if let Ok(v) = one.await {
            vals.push(v);
        }
    }
    Ok(vals)
}

/// JS: `expr` evaluated against every renderer's shadow root, in page order, a view nested in a
/// renderer's own shadow root (a view group's leaf) included: `document` in
/// `expr` is that root (its `body` the renderer's view — the first child that is not the
/// root's `<style>` — else the frame body), so one
/// expression reads a renderer and an embedded page alike. A throw is `null`.
fn shadow_each(expr: &str) -> String {
    format!(
        "(()=>{{const out=[]; const roots=[]; const walk=(r)=>{{roots.push(r); for(const e of r.querySelectorAll('*')) if(e.shadowRoot) walk(e.shadowRoot);}}; for(const b of [...document.querySelectorAll('[data-part=\"frame-body\"]')]) if(b.shadowRoot) walk(b.shadowRoot); for(const r of roots){{const doc=new Proxy(r,{{get(t,k){{if(k==='body') return [...t.children].find((e)=>e.localName!=='style'&&e.localName!=='link')||t.host; const v=Reflect.get(t,k,t); return typeof v==='function'?v.bind(t):v;}}}}); try{{out.push(((document)=>({expr}))(doc));}}catch(e){{out.push(null);}}}} return out;}})()"
    )
}

/// `expr` evaluated in every PANEL: each renderer's shadow root ([`shadow_each`]; only when
/// `url_has` is `None`), then every (matching) embedded frame — in-process frames in an
/// isolated world, out-of-process ones through their own target session.
async fn frame_eval(pg: &Page, expr: &str, url_has: Option<&str>) -> crate::Result<Vec<Value>> {
    let mut vals = Vec::new();
    if url_has.is_none() {
        vals.extend(
            pg.js(&shadow_each(expr))
                .await?
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
    }
    vals.extend(oopif_eval(pg, expr, url_has).await?);
    for fr in frames(pg).await? {
        if url_has.is_some_and(|u| !fr["url"].as_str().unwrap_or("").contains(u)) {
            continue;
        }
        let one = async {
            let w = pg
                .cdp(
                    "Page.createIsolatedWorld",
                    json!({"frameId": fr["id"], "worldName": "probe"}),
                )
                .await?;
            let r = pg.cdp("Runtime.evaluate", json!({"expression": expr, "contextId": w["executionContextId"], "returnByValue": true})).await?;
            crate::Result::Ok(r["result"]["value"].clone())
        };
        if let Ok(v) = one.await {
            vals.push(v);
        }
    }
    Ok(vals)
}

/// JS, a function of a view's root: press its enabled button that reads `label` in the card
/// that says `near`; whether there was one. A button's card is the largest element around it
/// with no other button of that label.
fn press_in_card(near: &str, label: &str) -> crate::Result<String> {
    Ok(format!(
        "(root) => {{ const same = (e) => [...e.querySelectorAll('button')].filter(b => b.textContent.trim() === {label}); const b = same(root).find(b => {{ let c = b; while (c.parentElement && same(c.parentElement).length === 1) c = c.parentElement; return !b.disabled && c.textContent.includes({near}); }}); if (b) b.click(); return !!b; }}",
        label = serde_json::to_string(label)?,
        near = serde_json::to_string(near)?,
    ))
}

impl Cell<'_> {
    /// Press the button `label` of the card that says `near`, in this cell's view
    /// ([`press_in_card`]); whether it was there to press.
    ///
    /// # Errors
    /// The page's.
    pub async fn press(&self, near: &str, label: &str) -> crate::Result<bool> {
        let press = press_in_card(near, label)?;
        let v = self
            .body()
            .eval(&format!("(e) => !!e.shadowRoot && ({press})(e.shadowRoot)"))
            .await?;
        Ok(v.as_bool() == Some(true))
    }
}

impl<'p> Ui<'p> {
    /// Every panel's text (renderers and embedded frames), each trimmed.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn panel_texts(&self) -> crate::Result<Vec<String>> {
        let v = frame_eval(
            self.page(),
            "document.body ? document.body.innerText : ''",
            None,
        )
        .await?;
        Ok(v.iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .collect())
    }

    /// Every panel's text, joined by newlines.
    ///
    /// # Errors
    /// As [`Ui::panel_texts`].
    pub async fn panel_text(&self) -> crate::Result<String> {
        let v = frame_eval(
            self.page(),
            "document.body ? document.body.innerText : ''",
            None,
        )
        .await?;
        Ok(v.iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n"))
    }

    /// Every embedded frame's url.
    ///
    /// # Errors
    /// As [`frames`].
    pub async fn frame_urls(&self) -> crate::Result<Vec<String>> {
        Ok(frames(self.page())
            .await?
            .iter()
            .map(|f| f["url"].as_str().unwrap_or("").to_string())
            .collect())
    }

    /// The running app's text, from whatever frame loads it.
    ///
    /// # Errors
    /// As [`frame_eval`].
    pub async fn app_text(&self, port: u16) -> crate::Result<String> {
        let v = frame_eval(
            self.page(),
            "document.body ? document.body.innerText : ''",
            Some(&format!(":{port}")),
        )
        .await?;
        Ok(v.iter().filter_map(Value::as_str).collect())
    }

    /// Click the first button whose text (leading icons such as ▶ ignored) starts with
    /// `label`, in any panel. A panel the AI just placed or updated may be redrawing: the
    /// button is waited for (up to `secs`), then clicked once. Whether it was clicked.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn press_panel_button(&self, label: &str, secs: f64) -> crate::Result<bool> {
        let expr = format!(
            "(()=>{{const b=[...document.querySelectorAll('button')].find(b=>!b.hidden&&!b.disabled&&b.getClientRects().length>0&&b.textContent.replace(/^[^\\p{{L}}\\p{{N}}]+/u,'').toLowerCase().startsWith({}));if(b){{b.click();return true}}return false}})()",
            serde_json::to_string(&label.to_lowercase())?
        );
        // the button appears in a panel frame, or is enabled again: read at each change of the page
        self.until(secs, || async {
            Ok(frame_eval(self.page(), &expr, None)
                .await?
                .iter()
                .any(crate::value::truthy))
        })
        .await
    }

    /// Whether at least `n` frame bodies have drawn a heading (every panel of a surface drew its view).
    ///
    /// # Errors
    /// The page's.
    pub async fn headings_drawn(&self, n: usize) -> crate::Result<bool> {
        Ok(
            frame_eval(self.page(), "!!document.querySelector('h3')", None)
                .await?
                .iter()
                .filter(|v| v.as_bool() == Some(true))
                .count()
                >= n,
        )
    }

    /// The text of every panel that holds at least `n` inputs (a form drawn).
    ///
    /// # Errors
    /// As [`frame_eval`].
    pub async fn forms_text(&self, n: usize) -> crate::Result<Vec<String>> {
        let v = frame_eval(
            self.page(),
            &format!(
                "document.querySelectorAll('input').length>={n} ? document.body.innerText : null"
            ),
            None,
        )
        .await?;
        Ok(v.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect())
    }

    /// Fill the first inputs of every panel that holds as many (each value as a person types it) and press the panel's first button; whether any panel took it.
    ///
    /// # Errors
    /// As [`frame_eval`].
    pub async fn fill_form_and_press(&self, values: &[&str]) -> crate::Result<bool> {
        let vals = serde_json::to_string(values)?;
        let expr = format!(
            "(()=>{{const i=[...document.querySelectorAll('input')]; const v={vals}; if(i.length<v.length) return false;
                const set=(e,x)=>{{e.value=x; e.dispatchEvent(new Event('input',{{bubbles:true}})); e.dispatchEvent(new Event('change',{{bubbles:true}}))}};
                v.forEach((x,k)=>set(i[k],x)); const b=document.querySelector('button'); if(b) b.click(); return true}})()"
        );
        Ok(frame_eval(self.page(), &expr, None)
            .await?
            .iter()
            .any(crate::value::truthy))
    }

    /// The texts of the panels' outputs: every element whose id starts with `prefix`, keyed by the rest of its id.
    ///
    /// # Errors
    /// As [`frame_eval`].
    pub async fn outputs(&self, prefix: &str) -> crate::Result<Map<String, Value>> {
        let expr = format!("JSON.stringify(Object.fromEntries([...document.querySelectorAll('[id^=\"{prefix}\"]')].map(e=>[e.id.slice({}),e.textContent])))", prefix.len());
        let vals = frame_eval(self.page(), &expr, None).await?;
        for v in vals {
            if let Some(s) = v.as_str().filter(|s| s.starts_with('{')) {
                if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(s) {
                    if !m.is_empty() {
                        return Ok(m);
                    }
                }
            }
        }
        Ok(Map::new())
    }

    /// Every frame on the page: its agent's id and the html its renderer drew (`None` when it drew none yet).
    ///
    /// # Errors
    /// The page's.
    pub async fn frame_bodies(&self) -> crate::Result<Vec<(String, Option<String>)>> {
        let v = self.run("frame_bodies", "(opt(() => all(['[data-part=\"frame\"]'])) ?? []).map(f => { const b = deep(f, '[data-part=\"frame-body\"]')[0]; const r = b && b.shadowRoot; return [f.dataset.agent || '', r ? r.innerHTML : null]; })").await?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                (
                    p[0].as_str().unwrap_or("").to_string(),
                    p[1].as_str().map(str::to_string),
                )
            })
            .collect())
    }

    /// The urls of the pages the panels embed (`iframe`, `embed`, `object`).
    ///
    /// # Errors
    /// The page's.
    pub async fn embedded_sources(&self) -> crate::Result<Vec<String>> {
        let v = self
            .run("embedded_sources", "(opt(() => all(['[data-part=\"frame-body\"]'])) ?? []).flatMap(b => b.shadowRoot ? [...b.shadowRoot.querySelectorAll('iframe,embed,object')].map(e => e.src || e.data || '') : [])")
            .await?;
        Ok(strings(&v))
    }

    /// Whether some panel embeds a page (`iframe`, `embed`, `object`).
    ///
    /// # Errors
    /// The page's.
    pub async fn has_embed(&self) -> crate::Result<bool> {
        Ok(self.run("has_embed", "opt(() => all(['[data-part=\"frame-body\"]']).some(b => b.shadowRoot && b.shadowRoot.querySelector('iframe,embed,object'))) === true").await?.as_bool() == Some(true))
    }

    /// The PDF each file view framed (`object` of a preview), read back as the bytes it holds: `{cell, b64}` or `{cell, error}`.
    ///
    /// # Errors
    /// The page's.
    pub async fn framed_pdfs(&self) -> crate::Result<Vec<Value>> {
        let v = self
            .run(
                "framed_pdfs",
                r#"Promise.all((opt(() => all(['[data-part="frame"]'])) ?? []).flatMap(f => [...(deep(f, '[data-part="frame-body"]')[0]?.shadowRoot?.querySelectorAll('object.pv-pdf') || [])].map(async o => {
              const cell = f.dataset.agent || '';
              try {
                const b = new Uint8Array(await (await fetch(o.data)).arrayBuffer());
                let s = ''; for (const x of b) s += String.fromCharCode(x);
                return {cell, b64: btoa(s)};
              } catch (e) { return {cell, error: String(e)}; }
            })))"#,
            )
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// The pictures panel `id` has painted, each as its `alt` (one the browser could not decode is not one).
    ///
    /// # Errors
    /// The page's.
    pub async fn painted_pictures(&self, id: &str) -> crate::Result<Vec<String>> {
        let id = serde_json::to_string(id)?;
        let v = self
            .run("painted_pictures", &format!("(opt(() => all(['[data-part=\"frame\"]'])) ?? []).filter(f => f.dataset.agent === {id}).flatMap(f => [...(deep(f, '[data-part=\"frame-body\"]')[0]?.shadowRoot?.querySelectorAll('img') || [])].filter(i => i.complete && i.naturalWidth > 0).map(i => i.alt))"))
            .await?;
        Ok(strings(&v))
    }

    /// The own widths (px) of the pictures panel `id` has painted.
    ///
    /// # Errors
    /// The page's.
    pub async fn picture_widths(&self, id: &str) -> crate::Result<Vec<u64>> {
        let id = serde_json::to_string(id)?;
        let v = self
            .run("picture_widths", &format!("(opt(() => all(['[data-part=\"frame\"]'])) ?? []).filter(f => f.dataset.agent === {id}).flatMap(f => [...(deep(f, '[data-part=\"frame-body\"]')[0]?.shadowRoot?.querySelectorAll('img') || [])].filter(i => i.complete && i.naturalWidth > 0).map(i => i.naturalWidth))"))
            .await?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .collect())
    }

    /// The width on the screen of the picture in agent `id`'s file view, and the page's own zoom.
    ///
    /// # Errors
    /// The page's; no picture there.
    pub async fn picture_looks(&self, id: &str) -> crate::Result<(f64, f64)> {
        let v = self
            .cell(id)
            .body()
            .eval("(b) => [b.shadowRoot.querySelector('img').getBoundingClientRect().width, visualViewport.scale]")
            .await?;
        match (v[0].as_f64(), v[1].as_f64()) {
            (Some(w), Some(page)) => Ok((w, page)),
            _ => Err(format!("ui step `picture_looks {id}` failed: {v}").into()),
        }
    }

    /// How the picture in agent `id`'s file view is drawn into its box (its computed `object-fit`).
    ///
    /// # Errors
    /// The page's; no picture there.
    pub async fn picture_fit(&self, id: &str) -> crate::Result<String> {
        let v = self
            .cell(id)
            .body()
            .eval("(b) => getComputedStyle(b.shadowRoot.querySelector('img')).objectFit")
            .await?;
        v.as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("ui step `picture_fit {id}` failed: {v}").into())
    }

    /// Where the picture in agent `id`'s file view stands: its width on the screen, how far into it
    /// (across, down) the point `part` of its pane is, the pane's scroll (left, top), the pane
    /// (x, y, width, height).
    ///
    /// # Errors
    /// The page's; no picture there.
    pub async fn picture_place(&self, id: &str, part: f64) -> crate::Result<Vec<f64>> {
        let js = format!("(b) => {{ const i = b.shadowRoot.querySelector('img'); const q = i.getBoundingClientRect(); const s = i.parentElement; const p = s.getBoundingClientRect(); return [q.width, (p.x + {part} * p.width - q.x) / q.width, (p.y + {part} * p.height - q.y) / q.height, s.scrollLeft, s.scrollTop, p.x, p.y, p.width, p.height]; }}");
        let v = self.cell(id).body().eval(&js).await?;
        let at: Vec<f64> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if at.len() == 9 {
            Ok(at)
        } else {
            Err(format!("ui step `picture_place {id}` failed: {v}").into())
        }
    }

    /// Safari's pinch over the PDF in agent `id`'s file view, through `scales`: Safari says one as
    /// gesture events, which this browser does not have. What came of it: whether the view took
    /// every event, how many times as large its viewer is drawn, and the width of its sheet and of
    /// all there is to scroll, in panes.
    ///
    /// # Errors
    /// The page's; no PDF there.
    pub async fn safari_pinch(&self, id: &str, scales: &[f64]) -> crate::Result<Value> {
        let js = r#"(b) => { const o = b.shadowRoot.querySelector('object'); const pane = b.shadowRoot.querySelector('.pv-pages'); const pinch = (...scales) => { const p = pane.getBoundingClientRect(); const say = (type, scale) => !o.dispatchEvent(Object.assign(new Event(type, {bubbles: true, cancelable: true, composed: true}), {scale, clientX: p.x + 9, clientY: p.y + 9})); const taken = [say('gesturestart', 1), ...scales.map((s) => say('gesturechange', s)), say('gestureend', scales.at(-1))].every(Boolean); const q = o.getBoundingClientRect(); const two = (v) => Math.round(v * 100) / 100; return [taken, two(q.width / p.width * pane.offsetWidth / o.offsetWidth), two(o.parentElement.offsetWidth / pane.clientWidth), two(pane.scrollWidth / pane.clientWidth)]; }; return pinch(...SCALES); }"#;
        let js = js.replace("SCALES", &serde_json::to_string(scales)?);
        self.cell(id).body().eval(&js).await
    }

    /// Whether any panel has drawn `text`: its markup (the frame's own and its renderer's) holds it.
    ///
    /// # Errors
    /// The page's.
    pub async fn some_panel_shows(&self, text: &str) -> crate::Result<bool> {
        let t = serde_json::to_string(text)?;
        Ok(self.run("some_panel_shows", &format!("opt(() => all(['[data-part=\"frame-body\"]']).some(b => (b.shadowRoot ? b.shadowRoot.textContent : '').includes({t}))) === true")).await?.as_bool() == Some(true))
    }

    /// The agent id of the first frame whose renderer shows `text`.
    ///
    /// # Errors
    /// The page's.
    pub async fn frame_showing(&self, text: &str) -> crate::Result<Option<String>> {
        let t = serde_json::to_string(text)?;
        let v = self
            .run(
                "frame_showing",
                &format!("opt(() => all(['[data-part=\"frame\"]']).find(f => (deep(f, '[data-part=\"frame-body\"]')[0]?.shadowRoot?.textContent || '').includes({t}))?.dataset.agent ?? null)"),
            )
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// Build → Run → Stop → edit + Build + Run, each observed on the page. RAPID: a check
    /// whose click found no button fails at once — nothing waits on an effect whose cause
    /// never happened; a check that passes returns on its first hit.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn reactive_check(
        &self,
        proj: &std::path::Path,
        port: u16,
    ) -> crate::Result<Map<String, Value>> {
        let pg = self.page();
        let mut r = Map::new();
        let set = |r: &mut Map<String, Value>, k: &str, v: bool| {
            r.insert(k.to_string(), Value::Bool(v));
        };
        let get =
            |r: &Map<String, Value>, k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);
        let has = |pat: &'static str| async move {
            Ok::<bool, Box<dyn std::error::Error + Send + Sync>>(
                Regex::new(pat)?.is_match(&self.panel_text().await?),
            )
        };
        let app_shows = |want: &'static str| async move {
            Ok::<bool, Box<dyn std::error::Error + Send + Sync>>(
                self.app_text(port).await?.contains(want),
            )
        };

        let c = self.press_panel_button("build", 8.0).await?;
        set(&mut r, "build_clicked", c);
        let v = get(&r, "build_clicked") && pg.until_fn(20.0, || has("built: Hello v1")).await?;
        set(&mut r, "build_logged", v);
        if !v {
            for t in self.panel_texts().await? {
                println!(
                    "panel ({} chars): {}",
                    t.len(),
                    t.chars().take(120).collect::<String>().replace('\n', " | ")
                );
            }
        }
        println!("reactive build_logged: {v}");
        let c = self.press_panel_button("run", 8.0).await?;
        set(&mut r, "run_clicked", c);
        let v = get(&r, "run_clicked") && pg.until_fn(20.0, || has(r"(?i)\brunning\b")).await?;
        set(&mut r, "run_status", v);
        println!("reactive run_status: {v}");
        let v = get(&r, "run_clicked") && pg.until_fn(25.0, || app_shows("Hello v1")).await?;
        set(&mut r, "app_shown", v);
        if get(&r, "run_clicked") && !get(&r, "app_shown") {
            // what the page holds instead: every frame's url, the app frame's src, the run log
            let diag = json!({
                "frames": self.frame_urls().await?,
                "app_src": self.embedded_sources().await?,
                "text": self.app_text(port).await?,
                "runlog": frame_eval(pg, "document.getElementById('l')?.textContent || null", None).await?.into_iter().filter(crate::value::truthy).take(4).collect::<Vec<_>>(),
            });
            println!(
                "app diag: {}",
                diag.to_string().chars().take(2000).collect::<String>()
            );
        }
        let c = self.press_panel_button("stop", 8.0).await?;
        set(&mut r, "stop_clicked", c);
        let v = get(&r, "stop_clicked")
            && pg
                .until_fn(20.0, || has(r"(?i)\bstopped\b|\bexited\b|\bdone\b"))
                .await?;
        set(&mut r, "stop_status", v);
        println!("reactive stop_status: {v}");
        std::fs::write(proj.join("app").join("title.txt"), "Hello v2")?;
        let rebuild = self.press_panel_button("build", 8.0).await?;
        let v = rebuild && pg.until_fn(20.0, || has("built: Hello v2")).await?;
        set(&mut r, "rebuilt", v);
        println!("reactive rebuilt: {v}");
        let rerun = self.press_panel_button("run", 8.0).await?;
        let v = rerun && pg.until_fn(25.0, || app_shows("Hello v2")).await?;
        set(&mut r, "app_changed", v);
        println!("reactive app_changed: {v}");
        self.press_panel_button("stop", 8.0).await?;
        Ok(r)
    }
}

/// An element the panel's author named by id (what a panel's own renderer drew), in cell `id`'s frame.
#[derive(Clone)]
pub struct Guest<'p> {
    ui: Ui<'p>,
    cell: String,
    element: String,
}

impl<'p> Cell<'p> {
    /// The element `element` (an id its author gave it) of this cell's panel.
    #[must_use]
    pub fn guest(&self, element: &str) -> Guest<'p> {
        Guest {
            ui: self.ui,
            cell: self.id.clone(),
            element: element.to_string(),
        }
    }
}

impl Guest<'_> {
    /// `f` over the element, `null` when the cell or the element is absent.
    async fn read(&self, what: &str, f: &str) -> crate::Result<Value> {
        let q = format!(
            "[data-agent={}][data-part=\"frame\"]",
            serde_json::to_string(&self.cell)?
        );
        self.ui
            .run(
                &format!("cell({}).guest({}) {what}", self.cell, self.element),
                &format!("(() => {{ const f = deep(document, {})[0]; const b = f && deep(f, '[data-part=\"frame-body\"]')[0]; const e = b && b.shadowRoot && b.shadowRoot.getElementById({}); return e ? ({f})(e) : null; }})()", serde_json::to_string(&q)?, serde_json::to_string(&self.element)?),
            )
            .await
    }

    /// Whether the panel has drawn it.
    ///
    /// # Errors
    /// The page's.
    pub async fn exists(&self) -> crate::Result<bool> {
        Ok(self.read("exists", "(e) => true").await?.as_bool() == Some(true))
    }

    /// Click it (the panel's own handler runs); whether it was there.
    ///
    /// # Errors
    /// The page's.
    pub async fn click(&self) -> crate::Result<bool> {
        Ok(self
            .read("click", "(e) => (e.click(), true)")
            .await?
            .as_bool()
            == Some(true))
    }

    /// Its text; `None` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn text(&self) -> crate::Result<Option<String>> {
        Ok(self
            .read("text", "(e) => e.textContent")
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// A playing media element's state `{t, w, err}`: its time, its picture's width, its error code; `Null` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn media(&self) -> crate::Result<Value> {
        self.read(
            "media",
            "(e) => ({t: e.currentTime, w: e.videoWidth, err: e.error && e.error.code})",
        )
        .await
    }
}

impl<'p> Ui<'p> {
    /// The rows of the `store` view an agent's own page draws (a page-level host's shadow root).
    ///
    /// # Errors
    /// The page's.
    pub async fn store_rows(&self) -> crate::Result<Vec<String>> {
        let v = self
            .page()
            .js("[...document.body.querySelectorAll('div')].flatMap(h => h.shadowRoot ? [...h.shadowRoot.querySelectorAll('.ro-view.store .body > div')].map(d => d.textContent.trim()) : [])")
            .await?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect())
    }

    /// The text of the view an agent's own page draws (a page-level host's shadow root).
    ///
    /// # Errors
    /// The page's.
    pub async fn agent_page_text(&self) -> crate::Result<String> {
        let v = self
            .page()
            .js("[...document.body.querySelectorAll('div')].flatMap(h => h.shadowRoot ? [...h.shadowRoot.children].filter(e => e.localName !== 'style').map(e => e.innerText) : []).join('\\n')")
            .await?;
        Ok(v.as_str().unwrap_or("").to_string())
    }

    /// Press the button `label` of the card that says `near`, in the view an agent's own page
    /// draws ([`press_in_card`]); whether it was there to press.
    ///
    /// # Errors
    /// The page's.
    pub async fn agent_page_press(&self, near: &str, label: &str) -> crate::Result<bool> {
        let press = press_in_card(near, label)?;
        let v = self
            .page()
            .js(&format!("[...document.body.querySelectorAll('div')].some(h => h.shadowRoot && ({press})(h.shadowRoot))"))
            .await?;
        Ok(v.as_bool() == Some(true))
    }

    /// Whether the page is a canvas: it holds the canvas or a frame of one.
    ///
    /// # Errors
    /// The page's.
    pub async fn is_canvas_page(&self) -> crate::Result<bool> {
        Ok(self.canvas().present().await? || !self.canvas().cells().await?.is_empty())
    }
}

impl<'p> AgentsList<'p> {
    fn scroller(&self) -> Part<'p> {
        self.ui.at(&[Q::part("agents-scroll")])
    }

    /// Whether the list's scrolling box holds more than `over` px beyond what it shows.
    ///
    /// # Errors
    /// The page's.
    pub async fn scrolls_over(&self, over: f64) -> crate::Result<bool> {
        Ok(self
            .scroller()
            .eval(&format!("(s) => s.scrollHeight - s.clientHeight > {over}"))
            .await?
            .as_bool()
            == Some(true))
    }

    /// The list's scroll offset; `None` when it is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn scroll_top(&self) -> crate::Result<Option<f64>> {
        Ok(self.scroller().eval("(s) => s.scrollTop").await?.as_f64())
    }

    /// The wheel turned `dy` px over the middle of the list.
    ///
    /// # Errors
    /// The list is absent.
    pub async fn wheel(&self, dy: f64) -> crate::Result<()> {
        self.scroller().wheel(dy).await
    }

    /// The wheel turned over the list ([`Self::wheel`]) until `part` (a row of it, or a part of
    /// a row) sits wholly inside the list's scrolling box, as a person scrolls to a row below
    /// the fold before pointing at it; a part already inside is left as it is. `false` when it
    /// is absent or never got inside.
    ///
    /// # Errors
    /// The page's.
    pub async fn wheel_to(&self, part: &Part<'_>) -> crate::Result<bool> {
        // how far `part` lies outside the box, up (negative) or down; 0 inside
        let outside = || async {
            let (Some(b), Some(r)) = (self.scroller().rect().await?, part.rect().await?) else {
                return Ok::<_, crate::Error>(None);
            };
            Ok(Some(if r.y < b.y {
                r.y - b.y
            } else if r.y + r.h > b.y + b.h {
                r.y + r.h - (b.y + b.h)
            } else {
                0.0
            }))
        };
        // a wheel the box takes short (it reached its end, or scrolls in steps) is turned again
        for _ in 0..3 {
            let Some(dy) = outside().await? else {
                return Ok(false);
            };
            if dy == 0.0 {
                return Ok(true);
            }
            self.wheel(dy).await?;
            if self
                .ui
                .until(super::ACT_S, || async { Ok(outside().await? == Some(0.0)) })
                .await?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `{top, id, off}`: the scroll offset, the first row wholly in view and its offset from the top of the box; null when the list is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn view(&self) -> crate::Result<Value> {
        self.scroller()
            .eval(
                "(s) => { const t = s.getBoundingClientRect().top; const r = [...s.querySelectorAll('[data-part^=\"agent-row:\"]')].find((e) => e.getBoundingClientRect().top >= t); return {top: s.scrollTop, id: r ? r.dataset.agent : null, off: r ? r.getBoundingClientRect().top - t : null}; }",
            )
            .await
    }
}

impl<'p> Sidebar<'p> {
    /// Whether child `id`'s show/hide control reads against the page behind it: its text is darker (`light`) or lighter than the page by 0.3 luminance.
    ///
    /// # Errors
    /// The page's.
    pub async fn readable(&self, id: &str, light: bool) -> crate::Result<bool> {
        let cmp = if light { "t < p - 0.3" } else { "t > p + 0.3" };
        let f = format!(
            "(e) => {{ const lum = (c) => {{ const m = c.match(/[\\d.]+/g).map(Number); return (0.2126 * m[0] + 0.7152 * m[1] + 0.0722 * m[2]) / 255; }}; const t = lum(getComputedStyle(e).color); const p = lum(getComputedStyle(document.body).backgroundColor); return {cmp}; }}"
        );
        Ok(self.toggle(id).eval(&f).await?.as_bool() == Some(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shadow_eval_binds_document_to_each_root() {
        let js = shadow_each("document.body.innerText");
        assert!(
            js.contains("b.shadowRoot")
                && js.contains("((document)=>(document.body.innerText))(doc)"),
            "{js}"
        );
        // the root's `<style>` comes first: `body` is the view after it
        assert!(
            js.contains("e.localName!=='style'") && js.contains("||t.host"),
            "{js}"
        );
    }
}
