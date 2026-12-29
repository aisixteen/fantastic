//! THE TABS OF A DOCK, FRAME BY FRAME (#1423): which tab the page showed in each frame it painted, against how
//! many tabs were picked by then. A pick drawn over by the group's older news shows for a frame or two: a read
//! after it sees only how it ended.

use serde_json::Value;

use super::Ui;

/// JS (over the driver's prelude, [`super::js::wrap`]): from now on note, as every frame is painted, how many tabs were
/// picked so far and which is shown; the page shows ONE tab strip, and is watched once. [`TABS_NOTED`] reads the notes.
const NOTE_TABS: &str = r#"(() => {
  const path = ['[data-part^="tab:"]'];
  const w = window.__tabs = {frames: 0, picks: 0, seen: []};
  // counted in the event that picks it: the view draws the pick in the same one, before the next frame
  for (const t of all(path)) t.addEventListener('click', () => { w.picks++; }, true);
  const look = () => {
    const on = (opt(() => all(path)) ?? []).filter((t) => t.getAttribute('aria-selected') === 'true');
    const s = {picks: w.picks, shown: on.map((t) => t.dataset.agent).join(' ')};
    w.frames++;
    const last = w.seen[w.seen.length - 1];
    if (JSON.stringify(last) !== JSON.stringify(s)) w.seen.push(s);
  };
  // a box of its own changes size at every frame: its observer runs last before that frame is painted
  const tick = document.body.appendChild(document.createElement('div'));
  tick.style.cssText = 'position:fixed;left:0;top:0;height:0;width:1px;visibility:hidden';
  new ResizeObserver(look).observe(tick);
  const next = () => requestAnimationFrame(() => { tick.style.width = w.frames % 2 ? '1px' : '2px'; next(); });
  next();
  return true;
})()"#;

/// JS: the notes since the last read. Two more frames are painted first.
const TABS_NOTED: &str = r#"(async () => {
  const w = window.__tabs, n = w.frames + 2;
  while (w.frames < n) await new Promise((r) => requestAnimationFrame(r));
  return w.seen.splice(0);
})()"#;

/// A painted state of the tab strip that differs from the one before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabShown {
    /// How many tabs were picked when it was painted, since [`Ui::note_tabs`].
    pub picks: u64,
    /// The agent whose tab is the selected one (none selected: empty).
    pub shown: String,
}

fn tab_shown(v: &Value) -> TabShown {
    TabShown {
        picks: v["picks"].as_u64().unwrap_or(0),
        shown: v["shown"].as_str().unwrap_or_default().to_string(),
    }
}

impl Ui<'_> {
    /// Start noting the shown tab in every painted frame (read with [`Ui::tabs_noted`]); once per page.
    ///
    /// # Errors
    /// No tab is drawn, or the page's.
    pub async fn note_tabs(&self) -> crate::Result<()> {
        self.run("dock.note_tabs", NOTE_TABS).await?;
        Ok(())
    }

    /// The states of the tab strip painted since the last read, in order.
    ///
    /// # Errors
    /// The page's.
    pub async fn tabs_noted(&self) -> crate::Result<Vec<TabShown>> {
        let v = self.run("dock.tabs_noted", TABS_NOTED).await?;
        Ok(v.as_array()
            .map(|a| a.iter().map(tab_shown).collect())
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_note_is_the_picks_and_the_shown_tab() {
        assert_eq!(
            tab_shown(&json!({"picks": 2, "shown": "g_b"})),
            TabShown {
                picks: 2,
                shown: "g_b".to_string()
            }
        );
    }
}
