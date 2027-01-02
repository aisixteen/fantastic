//! The state a chat row draws in the agents list (#714): its badge (`row-badge`, the kind in its
//! class), its word (`row-word`) and what they look like (the design's colours, ring, outline).

use serde_json::Value;

use super::{js_path, AgentsList, Q};

/// The page slot the watcher keeps the rows' states in.
const SLOT: &str = "__fc_states";

/// JS: the row's state now, `kind:word`, `none` for no badge.
const NOW: &str = "const nowOf = (r) => { const b = deep(r, '[data-part=\"row-badge\"]')[0], w = deep(r, '[data-part=\"row-word\"]')[0]; return (b ? b.className.replace('badge', '').trim() : 'none') + ':' + (w ? w.textContent : ''); };";

impl<'p> AgentsList<'p> {
    /// Start keeping every state the rows of `ids` draw, in order (what [`AgentsList::states`] reads).
    ///
    /// # Errors
    /// The list is absent.
    pub async fn watch_states(&self, ids: &[&str]) -> crate::Result<()> {
        let tree = js_path(&[Self::root(), Q::part("tree")]);
        let ids = serde_json::to_string(ids)?;
        let body = format!(
            "(() => {{ {NOW} if (window.{SLOT}) return true; window.{SLOT} = []; const t = one({tree}); const note = () => {{ for (const id of {ids}) {{ const r = deep(t, '[data-agent=\"' + id + '\"]')[0]; if (!r) continue; const now = id + ':' + nowOf(r); const last = window.{SLOT}.filter((x) => x.startsWith(id + ':')).pop(); if (last !== now) window.{SLOT}.push(now); }} }}; new MutationObserver(note).observe(t, {{childList: true, subtree: true, characterData: true, attributes: true}}); note(); return true; }})()"
        );
        self.ui.run("agents_list.watch_states", &body).await?;
        Ok(())
    }

    /// The states the watched rows drew, `id:kind:word`, in order.
    ///
    /// # Errors
    /// The page's.
    pub async fn states(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run("agents_list.states", &format!("window.{SLOT} || []"))
            .await?;
        Ok(super::strings(&v))
    }

    /// Chat `id`'s badge kind now (`active`, `failed`, `ask`, `paused`); `None` when it draws none (at rest, done).
    ///
    /// # Errors
    /// The page's.
    pub async fn badge_kind(&self, id: &str) -> crate::Result<Option<String>> {
        let v = self
            .row(id)
            .part("row-badge")
            .eval("(b) => b.className.replace('badge', '').trim()")
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// The picture agent `id`'s row draws: `robot <skin>`, or an icon's markup; `None` when the row is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn face_of(&self, id: &str) -> crate::Result<Option<String>> {
        let v = self
            .row(id)
            .part("row-face")
            .eval("(g) => { const c = g.querySelector('canvas'); return c ? 'robot ' + c.dataset.skin : g.querySelector('svg')?.outerHTML ?? ''; }")
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// Chat `id`'s state word (`thinking`, `writing`, `retrying`, `done`, `failed`, `asks you`); `None` when it shows none.
    ///
    /// # Errors
    /// The page's.
    pub async fn word_of(&self, id: &str) -> crate::Result<Option<String>> {
        self.row(id).part("row-word").text().await
    }

    /// Whether chat `id`'s badge is drawn (it has a box).
    ///
    /// # Errors
    /// The page's.
    pub async fn badge_shown(&self, id: &str) -> crate::Result<bool> {
        self.row(id).part("row-badge").shown().await
    }

    /// How chat `id`'s badge is drawn: kind, glyph, colours, ring, whether it stands around the whole picture (`around`), what its light does and the design's tokens; `null` when it has none.
    ///
    /// # Errors
    /// The page's.
    pub async fn badge_look(&self, id: &str) -> crate::Result<Value> {
        self.row(id).part("row-badge").eval(LOOK).await
    }
}

const LOOK: &str = r#"(b) => {
  const cs = getComputedStyle(b), f = b.parentElement.firstElementChild;
  const col = (e) => { const p = document.createElement('i'); p.style.color = e; document.body.appendChild(p); const c = getComputedStyle(p).color; p.remove(); return c; };
  const tok = (n) => col('var(' + n + ')');
  return {kind: b.className.replace('badge', '').trim(), glyph: b.textContent, shown: cs.display !== 'none',
    bg: cs.backgroundColor, fg: cs.color, ring: cs.boxShadow, light: getComputedStyle(b, '::before').animationName,
    around: (() => { const o = b.getBoundingClientRect(), i = f.getBoundingClientRect(); return o.left < i.left && o.top < i.top && o.right > i.right && o.bottom > i.bottom; })(),
    face: f && f !== b ? getComputedStyle(f).filter : 'none',
    tok: {warn: tok('--fc-color-status-warn'), warn_on: tok('--fc-color-status-warn-on'), error: tok('--fc-color-status-error'), ok: tok('--fc-color-status-ok'), ok_on: tok('--fc-color-status-ok-on'),
      subtle: tok('--fc-color-text-subtle'), info: tok('--fc-color-status-info'), accent_on: tok('--fc-color-accent-on'), cell: tok('--fc-color-surface-cell')}};
}"#;
