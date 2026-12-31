//! THE CHAT VIEW in the driver (#921): what a chat agent's renderer draws (`chat_renderer.js`).
//! A chat is found by its parts alone — the dialog (`dialog`), a bubble (`msg:user`,
//! `msg:assistant`), a run of tool calls (`tools`), a thinking box (`think`), an inquiry card
//! (`inquiry`), the input (`text`) and the Send button (`send`), the header's state (`state`).
//! A chat is addressed by agent (`Ui::chat_of`: the one drawn in that agent's frame) or by its
//! order on the page (`Ui::chat`: the nth dialog).

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{js, strings, Part, Ui, Q};

/// How long a chain must be over before [`Chat::wait_quiet`] takes it for ended.
pub const ENDED_HOLD_S: f64 = 3.0;

/// How often a waiting probe writes its progress line while a pass is live (the launcher
/// stops a test whose log is silent for its `no_progress_seconds`, 120 s by default).
const PROGRESS_EVERY: Duration = Duration::from_secs(60);

/// Which chat of the page.
#[derive(Clone)]
enum Scope {
    Nth(usize),
    Agent(String),
}

/// ONE CHAT VIEW on the page.
#[derive(Clone)]
pub struct Chat<'p> {
    ui: Ui<'p>,
    scope: Scope,
}

impl<'p> Ui<'p> {
    /// The open question the keyboard is at, in any chat: the text of the inquiry card that holds the focus; empty
    /// with none.
    ///
    /// # Errors
    /// The page's.
    pub async fn question_in_focus(&self) -> crate::Result<String> {
        let v = self
            .run("question_in_focus", "(() => { let e = document.activeElement; while (e?.shadowRoot?.activeElement) e = e.shadowRoot.activeElement; return e?.closest?.('[data-part=\"inquiry\"]')?.querySelector('[data-part=\"inquiry-question\"]')?.textContent ?? ''; })()")
            .await?;
        Ok(v.as_str().unwrap_or("").to_string())
    }

    /// The `n`th chat view on the page (by order of its dialog).
    #[must_use]
    pub fn chat(&self, n: usize) -> Chat<'p> {
        Chat {
            ui: *self,
            scope: Scope::Nth(n),
        }
    }

    /// The chat view drawn in agent `id`'s frame.
    #[must_use]
    pub fn chat_of(&self, id: &str) -> Chat<'p> {
        Chat {
            ui: *self,
            scope: Scope::Agent(id.to_string()),
        }
    }
}

/// JS (over the driver's prelude, [`js::wrap`]): from now on note, as every frame is painted, where the
/// composer's text and the conversation above it stand; the page shows ONE chat, and is watched once. The same expression
/// runs in a Chrome page and in a WebKitGTK window. [`COMPOSER_NOTED`] reads the notes.
pub const NOTE_COMPOSER: &str = r#"(() => {
  const t = one(['[data-part="text"]']), d = one(['[data-part="dialog"]']);
  const w = window.__composer = {frames: 0, seen: []};
  const look = () => {
    const s = {height: t.clientHeight, text: t.scrollHeight, top: Math.round(t.scrollTop), end: Math.round(d.scrollHeight - d.scrollTop - d.clientHeight), room: d.scrollHeight - d.clientHeight};
    w.frames++;
    const last = w.seen[w.seen.length - 1];
    if (JSON.stringify(last) !== JSON.stringify(s)) w.seen.push(s);
  };
  // a box of its own changes size at every frame: its observer, made after the view's own, runs last
  // before that frame is painted (a timer after the paint may already see the next key's layout)
  const tick = document.body.appendChild(document.createElement('div'));
  tick.style.cssText = 'position:fixed;left:0;top:0;height:0;width:1px;visibility:hidden';
  new ResizeObserver(look).observe(tick);
  const next = () => requestAnimationFrame(() => { tick.style.width = w.frames % 2 ? '1px' : '2px'; next(); });
  next();
  return true;
})()"#;

/// JS: the notes since the last read, each `{height, text, top, end, room}` a painted state that differs from
/// the one before it: the field's height and its text's, how far the text is scrolled in it, how far
/// the conversation is off its end, and how far it can scroll. Two more frames are painted first.
pub const COMPOSER_NOTED: &str = r#"(async () => {
  const w = window.__composer, n = w.frames + 2;
  while (w.frames < n) await new Promise((r) => requestAnimationFrame(r));
  return w.seen.splice(0);
})()"#;

/// JS: what the composer's height comes from, for a run whose field stopped growing: whether the box around the
/// field holds the field's text (`same`; `value` and `copy` are their lengths), and how high the browser drew
/// that copy (`drawn`) and the box (`grow`).
pub const COMPOSER_COPY: &str = r#"(() => {
  const t = one(['[data-part="text"]']), g = t.parentElement;
  return {same: t.value === g.dataset.text, value: t.value.length, copy: (g.dataset.text ?? '').length, drawn: getComputedStyle(g, '::after').height, grow: g.offsetHeight};
})()"#;

/// The expression (true or null) that says whether agent `id`'s frame has drawn its chat: for a page with no
/// CDP ([`Chat::drawn`] reads a Chrome page).
#[must_use]
pub fn drawn_expr(id: &str) -> String {
    let path = js::path(&[Q::of(id, "frame").css(), Q::part("dialog").css()]);
    format!(
        "(await {}).ok",
        js::wrap(&format!("opt(() => one({path}) && true)"))
    )
}

/// JS: a `part` under `root`.
const PARTS_OF: &str =
    "const P = (n, r = d) => deep(r, '[data-part=\"' + n + '\"]'); const T = (e) => e.textContent;";

impl<'p> Chat<'p> {
    /// JS: the chat's shadow root (`d`), or `null` before the chat has drawn.
    fn root(&self) -> String {
        match &self.scope {
            Scope::Nth(n) => format!("deep(document, '[data-part=\"dialog\"]')[{n}]?.getRootNode() ?? null"),
            Scope::Agent(id) => format!(
                "(() => {{ const f = deep(document, {})[0]; const g = f && deep(f, '[data-part=\"dialog\"]')[0]; return g ? g.getRootNode() : null; }})()",
                js::lit(&Q::of(id, "frame").css())
            ),
        }
    }

    /// `body` (JS over `d`, the chat's root, and `P(part, root)`, `T(element)`) as a step; `null` while the chat has not drawn.
    async fn read(&self, what: &str, body: &str) -> crate::Result<Value> {
        let step = format!("chat {what}");
        self.ui.run(&step, &format!("(() => {{ const d = {}; if (!d) return null; {PARTS_OF} return ({body}); }})()", self.root())).await
    }

    /// Whether the chat has drawn its dialog.
    ///
    /// # Errors
    /// The page's.
    pub async fn drawn(&self) -> crate::Result<bool> {
        Ok(!self.read("drawn", "true").await?.is_null())
    }

    /// Until the chat has drawn, at most `secs`.
    ///
    /// # Errors
    /// The page's.
    pub async fn wait_drawn(&self, secs: f64) -> crate::Result<bool> {
        self.ui.until(secs, || async { self.drawn().await }).await
    }

    /// What the chat shows: its person and agent bubbles (text), its code chips, its tool-call runs (title, verbs, calls), its inquiry cards (question, option labels, answered, status), the header's state, its name. `{}` before it has drawn.
    ///
    /// # Errors
    /// The page's.
    pub async fn rows(&self) -> crate::Result<Value> {
        let v = self
            .read(
                "rows",
                r#"({
              user: P('msg:user').map(T),
              agent: P('msg:assistant').map(T),
              code: P('code').map(T),
              tools: P('tools').map(g => ({n: P('tools-name', g).map(T)[0] || '', verbs: P('tools-verbs', g).map(T)[0] || '', calls: P('tool-call', g).length})),
              inquiries: P('inquiry').map(q => ({q: P('inquiry-question', q).map(T)[0] || '', options: P('inquiry-option', q).map(T), answered: q.dataset.state === 'answered', status: P('inquiry-status', q).map(T)[0] || ''})),
              state: {badge: P('badge')[0]?.dataset.state || '', badge_hidden: !!P('badge')[0]?.hidden, pill: P('state')[0]?.textContent || '', pill_hidden: !!P('state')[0]?.hidden},
              name: P('name').map(T)[0] || '',
            })"#,
            )
            .await?;
        Ok(if v.is_null() { json!({}) } else { v })
    }

    /// The rows once `pred` holds of them, read at each change of the page for `secs`; the last rows read.
    ///
    /// # Errors
    /// The page's.
    pub async fn rows_until(
        &self,
        secs: f64,
        pred: impl Fn(&Value) -> bool,
    ) -> crate::Result<Value> {
        let got = std::sync::Mutex::new(json!({}));
        self.ui
            .until(secs, || async {
                let now = self.rows().await?;
                let hit = now.as_object().is_some_and(|o| !o.is_empty()) && pred(&now);
                *got.lock().expect("lock") = now;
                Ok(hit)
            })
            .await?;
        Ok(got.into_inner().expect("lock"))
    }

    /// The thinking boxes: how many are open (live) and the text of each.
    ///
    /// # Errors
    /// The page's.
    pub async fn thinking(&self) -> crate::Result<Value> {
        let v = self.read("thinking", "({live: P('think').filter(t => t.getAttribute('aria-busy') === 'true').length, thoughts: P('think-body').map(T)})").await?;
        Ok(if v.is_null() { json!({}) } else { v })
    }

    /// The cost the chat shows (#970): the head's running total (`""` while hidden) and the
    /// small cost under each assistant bubble and on each run of tool calls, in order. `{}` before it has drawn.
    ///
    /// # Errors
    /// The page's.
    pub async fn cost(&self) -> crate::Result<Value> {
        let v = self.read("cost", "({head: P('cost').filter(c => !c.hidden).map(T)[0] || '', passes: P('pass-cost').map(T)})").await?;
        Ok(if v.is_null() { json!({}) } else { v })
    }

    /// The line under the conversation: `{backend, model, context, tokens, cache}`, each part's text
    /// (absent when it is not shown).
    ///
    /// # Errors
    /// The page's.
    pub async fn about(&self) -> crate::Result<Value> {
        let v = self.read("about", "Object.fromEntries(['backend', 'model', 'context', 'tokens', 'cache'].flatMap(p => P(p).map(n => [p, T(n)])))").await?;
        Ok(if v.is_null() { json!({}) } else { v })
    }

    /// The header state's phase and reason (`""` when it has none).
    ///
    /// # Errors
    /// The page's.
    pub async fn phase(&self) -> crate::Result<(String, String)> {
        let v = self.read("phase", "({phase: P('state')[0]?.dataset.phase || '', reason: P('state')[0]?.dataset.reason || ''})").await?;
        Ok((
            v["phase"].as_str().unwrap_or("").to_string(),
            v["reason"].as_str().unwrap_or("").to_string(),
        ))
    }

    /// The bubbles in the order the dialog draws them: `(role, text)`.
    ///
    /// # Errors
    /// The page's.
    pub async fn sequence(&self) -> crate::Result<Vec<(String, String)>> {
        let v = self.read("sequence", "deep(d, '[data-part^=\"msg:\"]').map(m => [m.dataset.part.slice(4), m.textContent])").await?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                (
                    p[0].as_str().unwrap_or("").to_string(),
                    p[1].as_str().unwrap_or("").to_string(),
                )
            })
            .collect())
    }

    /// The person's messages no call has read yet (#1354), in the order the dialog draws them: the
    /// bubbles with the word that they wait under them.
    ///
    /// # Errors
    /// The page's.
    pub async fn waiting(&self) -> crate::Result<Vec<String>> {
        Ok(strings(
            &self
                .read(
                    "waiting",
                    "deep(d, '[data-part=\"msg:user\"]').filter(m => P('waiting', m.parentNode).length > 0).map(T)",
                )
                .await?,
        ))
    }

    /// Type `text` into the chat's input and press Send, as a person does (the input and the button are the page's own).
    ///
    /// # Errors
    /// The input or the button is missing, covered, or the text did not read back.
    pub async fn say(&self, text: &str) -> crate::Result<()> {
        self.type_and_press(text, "send").await
    }

    /// Type `text` into the chat's input and press "Send now" (#1103), the control that cuts the reply in flight.
    ///
    /// # Errors
    /// The input or the control is missing, hidden, covered, or the text did not read back.
    pub async fn say_now(&self, text: &str) -> crate::Result<()> {
        self.type_and_press(text, "send-now").await
    }

    /// Type `text`, press `button`, and see the send start: the page empties its input the moment a send starts, so
    /// an input still holding the text means the press landed beside the button (the layout moved between finding its
    /// point and the click). Only then is it pressed again, so a send can never go twice.
    async fn type_and_press(&self, text: &str, button: &str) -> crate::Result<()> {
        let input = self.ui.at(&self.parts_path("text")?);
        input.type_text(text).await?;
        let press = self.ui.at(&self.parts_path(button)?);
        for _ in 0..3 {
            press.click().await?;
            if self
                .ui
                .pg
                .until_fn(5.0, || async {
                    Ok(input.value().await?.is_some_and(|v| v.trim().is_empty()))
                })
                .await?
            {
                return Ok(());
            }
        }
        Err(format!(
            "ui step `{button}` failed: three presses and the input still holds {:?}",
            input.value().await?
        )
        .into())
    }

    /// The part `name` of this chat (a control: `stop`, `clear`, `earlier`, `down`, `send`; the
    /// input `text`; the `dialog`), to read and to press.
    ///
    /// # Errors
    /// A chat by order other than the first has no path to act on.
    pub fn part(&self, name: &str) -> crate::Result<Part<'p>> {
        Ok(self.ui.at(&self.parts_path(name)?))
    }

    /// Press `key` (`Enter`, `Escape`, `Backspace`) in the chat's input, Shift held when `shift`, as a person
    /// does: the input takes the focus first, then the key goes down and up.
    ///
    /// # Errors
    /// The input is missing or does not take the focus, a key the driver does not know, or the page's.
    pub async fn key(&self, key: &str, shift: bool) -> crate::Result<()> {
        let (code, vk, text) = match key {
            "Enter" => ("Enter", 13, "\r"),
            "Escape" => ("Escape", 27, ""),
            "Backspace" => ("Backspace", 8, ""),
            other => return Err(format!("ui step `chat key {other}` failed: no such key").into()),
        };
        self.part("text")?.focus().await?;
        let modifiers = if shift { 8 } else { 0 };
        let mut down = json!({"type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers});
        if !text.is_empty() {
            down["text"] = json!(text);
        }
        self.ui.pg.cdp("Input.dispatchKeyEvent", down).await?;
        self.ui
            .pg
            .cdp(
                "Input.dispatchKeyEvent",
                json!({"type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers}),
            )
            .await?;
        Ok(())
    }

    /// Turn the mouse wheel by `dy` over the middle of the dialog (a negative `dy` scrolls up), as a person scrolls it.
    ///
    /// # Errors
    /// The dialog is not drawn, or the page's.
    pub async fn scroll(&self, dy: f64) -> crate::Result<()> {
        self.part("dialog")?.wheel(dy).await
    }

    /// Whether the chat stands: no call runs (its Stop is gone), and the last answer is drawn from the store (it has
    /// its "back to here"). The end of a call draws the stored messages in place of the live text, which moves
    /// what stands under them: a click on an inquiry's option is aimed once this holds.
    ///
    /// # Errors
    /// The page's.
    pub async fn at_rest(&self) -> crate::Result<bool> {
        Ok(self
            .read(
                "at_rest",
                "(() => { const m = P('msg:assistant').at(-1); return P('stop').every(b => b.hidden) && !!m && P('rewind', m.parentElement).length > 0; })()",
            )
            .await?
            .as_bool()
            == Some(true))
    }

    /// Whether the dialog shows its end: scrolled to its last message.
    ///
    /// # Errors
    /// The page's.
    pub async fn at_end(&self) -> crate::Result<bool> {
        Ok(self
            .read(
                "at_end",
                "(() => { const g = P('dialog')[0]; return !!g && g.scrollHeight - g.scrollTop - g.clientHeight < 2; })()",
            )
            .await?
            .as_bool()
            == Some(true))
    }

    /// The path to a part of this chat (its frame, then the part), for an agent-scoped chat; a chat by order has none.
    fn parts_path(&self, part: &str) -> crate::Result<Vec<Q>> {
        match &self.scope {
            Scope::Agent(id) => Ok(vec![Q::of(id, "frame"), Q::part(part)]),
            Scope::Nth(0) => Ok(vec![Q::part(part)]),
            Scope::Nth(n) => Err(format!("ui step `chat({n}) {part}` failed: only the first chat by order can be acted on (use chat_of)").into()),
        }
    }

    /// The texts of the messages a rewind set aside, as its opened line shows them (#1355).
    ///
    /// # Errors
    /// The chat has no such line, or the page could not be read.
    pub async fn aside_texts(&self) -> crate::Result<Vec<Value>> {
        let said = self
            .part("aside-rows")?
            .eval(
                "(e) => [...e.querySelectorAll('[data-part^=\"msg:\"]')].map((m) => m.textContent)",
            )
            .await?;
        Ok(said.as_array().cloned().unwrap_or_default())
    }

    /// The sender lines the chat's messages show, in order: each line's text and its picture's markup, empty for a
    /// line with none (#1312).
    ///
    /// # Errors
    /// The page's.
    pub async fn senders(&self) -> crate::Result<Vec<(String, String)>> {
        let v = self
            .read(
                "senders",
                "P('sender').map(s => [T(s), P('sender-face', s).map(p => p.hidden || !p.firstElementChild ? '' : p.firstElementChild.outerHTML)[0] || ''])",
            )
            .await?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .map(|l| {
                let part = |i: usize| l[i].as_str().unwrap_or_default().to_string();
                (part(0), part(1))
            })
            .collect())
    }

    /// The card of embedded agent `agent` (an `embed` row drawn by that agent's own renderer).
    #[must_use]
    pub fn card(&self, agent: &str) -> Part<'p> {
        self.ui.at(&[Q::of(agent, "card")])
    }

    /// A part drawn inside the card of embedded agent `agent` (what its own renderer drew).
    #[must_use]
    pub fn card_part(&self, agent: &str, part: &str) -> Part<'p> {
        self.ui.at(&[Q::of(agent, "card"), Q::part(part)])
    }

    /// Press the ✕ of embedded agent `agent`'s card: the person takes the card out of the chat (#339).
    /// The wheel turns over the dialog until the ✕ is in it, as a person scrolls to a card further up.
    ///
    /// # Errors
    /// No such card, or its ✕ is covered.
    pub async fn remove_card(&self, agent: &str) -> crate::Result<()> {
        let x = self.card_part(agent, "card-remove");
        let dialog = self.part("dialog")?;
        for _ in 0..20 {
            let (Some(at), Some(pane)) = (x.rect().await?, dialog.rect().await?) else {
                break;
            };
            let mid = at.y + at.h / 2.0;
            if mid > pane.y && mid < pane.y + pane.h {
                break;
            }
            self.scroll(mid - (pane.y + pane.h / 2.0)).await?;
        }
        x.click().await
    }

    /// Click the option `label` of the first open inquiry card.
    ///
    /// # Errors
    /// No such option, or it is covered.
    pub async fn choose(&self, label: &str) -> crate::Result<()> {
        let n = self.read("choose", &format!("(() => {{ const i = P('inquiry-option').findIndex(b => b.textContent === {}); if (i < 0) throw new Error('no option ' + {}); return i; }})()", js::lit(label), js::lit(label))).await?;
        let i = n
            .as_u64()
            .ok_or_else(|| format!("ui step `chat choose {label}` failed: no such option"))?;
        let base = self.parts_path("inquiry-option")?;
        // the i-th option: the path reaches them all in order, so click by position through the page
        let at = self
            .ui
            .run(
                &format!("chat choose {label}"),
                &format!(
                    "hit(all({})[{i}])",
                    js::path(&base.iter().map(Q::css).collect::<Vec<_>>())
                ),
            )
            .await?;
        let (x, y) = (
            at["x"].as_f64().unwrap_or(f64::NAN),
            at["y"].as_f64().unwrap_or(f64::NAN),
        );
        if !x.is_finite() || !y.is_finite() {
            return Err(
                format!("ui step `chat choose {label}` failed: no point to click ({at})").into(),
            );
        }
        self.ui.page().click_at(x, y).await
    }

    /// Answer the open question in words of one's own: type `text` into its field, press its button.
    ///
    /// # Errors
    /// No question is open, or its field or button is covered.
    pub async fn answer_own(&self, text: &str) -> crate::Result<()> {
        self.part("inquiry-text")?.type_text(text).await?;
        self.part("inquiry-answer")?.click().await
    }

    /// The line of a correction the kernel wrote (its `report`): `{open, line, text, own}`, its text as far as it
    /// shows (40 characters), and whether that text has a ground of its own.
    ///
    /// # Errors
    /// The chat has no such line, or the page's.
    pub async fn correction(&self) -> crate::Result<Value> {
        self.part("report")?
            .eval("(e) => { const t = e.querySelector('[data-part=\"tool-text\"]'); return {open: e.open, line: e.querySelector('summary').textContent, text: t.checkVisibility() ? t.textContent.slice(0, 40) : '', own: getComputedStyle(t).backgroundColor !== getComputedStyle(e).backgroundColor}; }")
            .await
    }

    /// Open every tool-call run (its details), as a click on each head would.
    ///
    /// # Errors
    /// The page's.
    pub async fn open_tools(&self) -> crate::Result<()> {
        self.read(
            "open_tools",
            "(P('tools').forEach(g => { g.open = true; }), true)",
        )
        .await
        .map(|_| ())
    }

    /// Whether the bubbles of at least `min` characters, and the column, fit: `{n, column_fits, bubbles_fit}`.
    ///
    /// # Errors
    /// The page's.
    pub async fn bubble_fit(&self, min: usize) -> crate::Result<Value> {
        self.read(
            "bubble_fit",
            &format!(
                "(() => {{ const col = P('dialog')[0]; const c = col.getBoundingClientRect(); const b = deep(d, '[data-part^=\"msg:\"]').filter(m => m.textContent.length >= {min}); return {{n: b.length, column_fits: col.scrollWidth <= col.clientWidth, bubbles_fit: b.every(m => m.scrollWidth <= m.clientWidth && m.getBoundingClientRect().right <= c.right + 1)}}; }})()"
            ),
        )
        .await
    }

    /// Whether the tool runs, their texts and the column stay inside the column's right edge: `{pres, column_fits, inside}`.
    ///
    /// # Errors
    /// The page's.
    pub async fn tools_fit(&self) -> crate::Result<Value> {
        self.read(
            "tools_fit",
            "(() => { const col = P('dialog')[0]; const c = col.getBoundingClientRect(); const pres = P('tool-text'); const boxes = [...P('tools'), ...pres]; return {pres: pres.length, column_fits: col.scrollWidth <= col.clientWidth, inside: boxes.every(b => b.getBoundingClientRect().right <= c.right + 1)}; })()",
        )
        .await
    }

    /// Keep a record, as the bubbles change, of every agent bubble whose text holds `needle` (what a bubble shows live, before it settles); [`Chat::recorded`] reads it.
    ///
    /// # Errors
    /// The page's.
    pub async fn record_agent_text(&self, needle: &str) -> crate::Result<()> {
        self.read(
            "record_agent_text",
            &format!(
                "(() => {{ window.__chat_recorded = []; new MutationObserver(() => {{ for (const m of P('msg:assistant')) if (m.textContent.includes({}) && !window.__chat_recorded.includes(m.textContent)) window.__chat_recorded.push(m.textContent); }}).observe(P('dialog')[0], {{childList: true, subtree: true, characterData: true}}); return true; }})()",
                js::lit(needle)
            ),
        )
        .await
        .map(|_| ())
    }

    /// The chat's robot now (#1481): `{mood, skin, label, colours, box, field, view}`: its mood, its skin, its accessible label, how
    /// many colours its picture has (one: nothing is drawn), and where it, the composer's field and the
    /// view stand (`{x, y, w, h}`).
    ///
    /// # Errors
    /// The page's.
    pub async fn robot(&self) -> crate::Result<Value> {
        self.read(
            "robot",
            "(() => { const c = P('robot')[0]; const at = (e) => { const b = e.getBoundingClientRect(); return {x: b.x, y: b.y, w: b.width, h: b.height}; }; const px = new Uint32Array(c.getContext('2d').getImageData(0, 0, c.width, c.height).data.buffer); return {mood: c.dataset.mood, skin: c.dataset.skin, label: c.getAttribute('aria-label'), colours: new Set(px).size, box: at(c), field: at(P('text')[0]), view: at(d.host)}; })()",
        )
        .await
    }

    /// Keep, from now on, each mood the chat's robot comes to and count its drawings; [`Chat::robot_seen`] reads them.
    ///
    /// # Errors
    /// The page's.
    pub async fn watch_robot(&self) -> crate::Result<()> {
        self.read(
            "watch_robot",
            "(() => { const c = P('robot')[0], w = c.watched = {moods: [c.dataset.mood], draws: 0}; const pen = c.getContext('2d'), draw = pen.drawImage; pen.drawImage = function (...a) { w.draws++; return draw.apply(this, a); }; new MutationObserver((all) => { all.slice(1).forEach((m) => w.moods.push(m.oldValue)); w.moods.push(c.dataset.mood); }).observe(c, {attributes: true, attributeFilter: ['data-mood'], attributeOldValue: true}); return true; })()",
        )
        .await
        .map(|_| ())
    }

    /// What [`Chat::watch_robot`] kept: the moods in their order, and the drawings so far.
    ///
    /// # Errors
    /// The page's.
    pub async fn robot_seen(&self) -> crate::Result<(Vec<String>, u64)> {
        let v = self.read("robot_seen", "P('robot')[0].watched").await?;
        Ok((strings(&v["moods"]), v["draws"].as_u64().unwrap_or(0)))
    }

    /// The texts [`Chat::record_agent_text`] kept.
    ///
    /// # Errors
    /// The page's.
    pub async fn recorded(&self) -> crate::Result<Vec<String>> {
        Ok(strings(
            &self
                .ui
                .run("chat recorded", "window.__chat_recorded || []")
                .await?,
        ))
    }

    /// The AI's last words: its last agent bubble with text, skipping one that is only call markup (a malformed call shows as text but is no answer).
    ///
    /// # Errors
    /// The page's.
    pub async fn answer(&self) -> crate::Result<String> {
        let v = self
            .read(
                "answer",
                "(() => { const m = P('msg:assistant').filter(x => { const t = x.textContent.trim(); return t && !/^(<?\\/?call\\b[^>]*>\\s*)+$/.test(t); }); return m.length ? m[m.length - 1].textContent : ''; })()",
            )
            .await?;
        Ok(v.as_str().unwrap_or("").to_string())
    }

    /// Until the chain is OVER — the header state says idle with a reason that names no work still awaited — or, when that never arrives, until the chat has answered in words and gone QUIET `quiet` s.
    ///
    /// # Errors
    /// The page's.
    pub async fn wait_quiet(&self, total: f64, quiet: f64) -> crate::Result<bool> {
        let deadline = Instant::now() + Duration::from_secs_f64(total);
        let (mut last_n, mut since) = (-1_i64, Instant::now());
        let mut seen_live = false;
        let mut ended: Option<Instant> = None;
        // the log line a waiting probe writes: when the chat moves (a new row, a new phase)
        // and once a minute while a pass is live, so the launcher's no-progress stop sees a
        // working chat and still stops one that went silent
        let (mut shown, mut shown_at) = ((-1_i64, String::new()), Instant::now());
        while Instant::now() < deadline {
            let got = self.read("wait_quiet", "({n: P('msg:user').length + P('msg:assistant').length, said: P('msg:assistant').some(m => m.textContent.trim()), phase: P('state')[0]?.dataset.phase || '', reason: P('state')[0]?.dataset.reason || ''})").await?;
            let n = got["n"].as_i64().unwrap_or(0);
            let said = got["said"].as_bool().unwrap_or(false);
            let phase = got["phase"].as_str().unwrap_or("");
            let reason = got["reason"].as_str().unwrap_or("");
            let thinking = ["thinking", "streaming", "tool_calling"].contains(&phase);
            if thinking {
                seen_live = true;
            }
            let now = (n, phase.to_string());
            if now != shown || (thinking && shown_at.elapsed() >= PROGRESS_EVERY) {
                println!(
                    "  · chat: {n} messages · {}",
                    if phase.is_empty() { "-" } else { phase }
                );
                (shown, shown_at) = (now, Instant::now());
            }
            if seen_live && said && !thinking && !reason.is_empty() {
                let at = *ended.get_or_insert_with(Instant::now);
                if at.elapsed().as_secs_f64() >= ENDED_HOLD_S {
                    return Ok(true);
                }
            } else {
                ended = None;
            }
            if n != last_n || thinking {
                last_n = n;
                since = Instant::now();
            } else if said && since.elapsed().as_secs_f64() >= quiet {
                return Ok(true);
            }
            // NO EVENT: going QUIET is the absence of one, measured on this grain
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Ok(false)
    }

    /// How each bubble of a message to the chat (`msg:user`) is drawn, in order: `{text, muted, back, side}`, its
    /// text, whether it is a muted row, its background, and the side of the dialog it stands at.
    ///
    /// # Errors
    /// The page's.
    pub async fn user_looks(&self) -> crate::Result<Vec<Value>> {
        let v = self
            .read(
                "user_looks",
                "P('msg:user').map(m => { const c = P('dialog')[0].getBoundingClientRect(), b = m.getBoundingClientRect(); return {text: T(m), muted: m.parentNode.classList.contains('muted'), back: getComputedStyle(m).backgroundColor, side: b.left - c.left < c.right - b.right ? 'left' : 'right'}; })",
            )
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
}
