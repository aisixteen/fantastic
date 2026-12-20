//! THE FILE TREE in the driver (#921): the tree view a folder agent draws (`tree_panel.js`) and the
//! previewer a file agent draws (`preview_view.js`), addressed by their parts: the view
//! (`tree-view`), its filter and list, a row per path (`tree-row:<path>`; an agent's row carries
//! `data-agent`), a row's twisty and glyph, and the previewed text (`preview-code`). A row's flags
//! (`cur`, `marked`, `hidden`, ...) are its `data-flags`.

use super::{js, Part, Ui, Q};

/// ONE TREE VIEW: the tree drawn in agent `cell`'s frame.
#[derive(Clone)]
pub struct Tree<'p> {
    ui: Ui<'p>,
    cell: String,
}

impl<'p> Ui<'p> {
    /// The tree view drawn in agent `cell`'s frame.
    #[must_use]
    pub fn tree(&self, cell: &str) -> Tree<'p> {
        Tree {
            ui: *self,
            cell: cell.to_string(),
        }
    }

    /// The text the previewer in agent `cell`'s frame shows; `None` when it shows none.
    ///
    /// # Errors
    /// The page's.
    pub async fn preview_text(&self, cell: &str) -> crate::Result<Option<String>> {
        self.at(&[Q::of(cell, "frame"), Q::part("preview-code")])
            .text()
            .await
    }

    /// The Source chip of the previewer in agent `cell`'s frame (a Markdown file shows one: its
    /// source, or the file rendered).
    #[must_use]
    pub fn preview_source(&self, cell: &str) -> Part<'p> {
        self.at(&[Q::of(cell, "frame"), Q::part("preview.source")])
    }

    /// The agent whose frame shows a preview that holds `text`, if one does.
    ///
    /// # Errors
    /// The page's.
    pub async fn preview_showing(&self, text: &str) -> crate::Result<Option<String>> {
        let v = self
            .run(
                "preview_showing",
                &format!("opt(() => all([{}]).find(f => deep(f, {}).some(p => txt(p).includes({})))?.dataset.agent ?? null)", js::lit(&Q::part("frame").css()), js::lit(&Q::part("preview-code").css()), js::lit(text)),
            )
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// The agent (other than `except`) whose frame holds the tree row of `path`, if one does.
    ///
    /// # Errors
    /// The page's.
    pub async fn tree_listing(&self, path: &str, except: &str) -> crate::Result<Option<String>> {
        let v = self
            .run(
                "tree_listing",
                &format!(
                    "opt(() => all([{}]).find(f => f.dataset.agent !== {} && deep(f, {}).length > 0)?.dataset.agent ?? null)",
                    js::lit(&Q::part("frame").css()),
                    js::lit(except),
                    js::lit(&Q::part(&format!("tree-row:{path}")).css())
                ),
            )
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// Drag the source `src` (a row of a tree) onto the canvas at (x, y): dragstart on the row, then dragover and drop on the canvas, with one DataTransfer (CDP drags are not reliable). Whether the drop carried the tree's payload.
    ///
    /// # Errors
    /// The row is absent, or the page's.
    pub async fn drag_to_canvas(&self, src: &Part<'_>, x: i64, y: i64) -> crate::Result<bool> {
        let o = format!("{{bubbles:true,cancelable:true,dataTransfer:dt,clientX:{x},clientY:{y}}}");
        let canvas = js::lit(&Q::part("canvas").css());
        let v = src
            .eval(&format!(
                "(row) => {{ const dt = new DataTransfer(); row.dispatchEvent(new DragEvent('dragstart', {{bubbles:true,cancelable:true,dataTransfer:dt}})); const c = deep(document, {canvas})[0]; const o = {o}; c.dispatchEvent(new DragEvent('dragover', o)); c.dispatchEvent(new DragEvent('drop', o)); return dt.getData('application/x-fantastic-tree').length > 0; }}"
            ))
            .await?;
        Ok(v.as_bool() == Some(true))
    }
}

impl<'p> Tree<'p> {
    fn base(&self) -> Vec<Q> {
        vec![Q::of(&self.cell, "frame")]
    }

    fn at(&self, tail: &[Q]) -> Part<'p> {
        let mut p = self.base();
        p.extend_from_slice(tail);
        self.ui.at(&p)
    }

    /// The row of `path`.
    #[must_use]
    pub fn row(&self, path: &str) -> Part<'p> {
        self.at(&[Q::part(&format!("tree-row:{path}"))])
    }

    /// The row of agent `id` (an agent the canvas reflects of itself).
    #[must_use]
    pub fn agent_row(&self, id: &str) -> Part<'p> {
        self.at(&[Q {
            agent: Some(id.to_string()),
            part: Some("tree-row:".to_string()),
            prefix: true,
        }])
    }

    /// Whether the tree has drawn its view.
    ///
    /// # Errors
    /// The page's.
    pub async fn drawn(&self) -> crate::Result<bool> {
        self.at(&[Q::part("tree-view")]).present().await
    }

    /// Whether the row of `path` is listed.
    ///
    /// # Errors
    /// The page's.
    pub async fn lists(&self, path: &str) -> crate::Result<bool> {
        self.row(path).present().await
    }

    /// The flags of a row (`cur`, `marked`, `hidden`, `agent`, ...); empty when the row is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn flags(row: &Part<'_>) -> crate::Result<Vec<String>> {
        Ok(row
            .attr("data-flags")
            .await?
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect())
    }

    /// Whether `row` carries `flag`.
    ///
    /// # Errors
    /// The page's.
    pub async fn has_flag(row: &Part<'_>, flag: &str) -> crate::Result<bool> {
        Ok(Self::flags(row).await?.iter().any(|f| f == flag))
    }

    /// The glyph (badge) text of an agent's row; `None` when the row is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn badge(&self, id: &str) -> crate::Result<Option<String>> {
        let mut path = self.base();
        path.push(Q {
            agent: Some(id.to_string()),
            part: Some("tree-row:".to_string()),
            prefix: true,
        });
        path.push(Q::part("tree-glyph"));
        self.ui.at(&path).text().await
    }

    /// Open or close the folder `path`: a click on its twisty.
    ///
    /// # Errors
    /// The twisty is absent, covered or outside the viewport.
    pub async fn toggle(&self, path: &str) -> crate::Result<()> {
        self.at(&[Q::part(&format!("tree-row:{path}")), Q::part("tree-twisty")])
            .click()
            .await
    }

    /// Type `text` into the filter (replacing what it held), as typing does.
    ///
    /// # Errors
    /// The filter is absent, or the text did not read back.
    pub async fn set_filter(&self, text: &str) -> crate::Result<()> {
        let f = self.at(&[Q::part("tree-filter")]);
        f.eval(&format!("(e) => {{ e.value = {}; e.dispatchEvent(new Event('input', {{bubbles: true}})); return true; }}", js::lit(text))).await?;
        let got = f.value().await?;
        if got.as_deref() != Some(text) {
            return Err(format!(
                "ui step `tree({}).set_filter` failed: it reads back {got:?}, set {text:?}",
                self.cell
            )
            .into());
        }
        Ok(())
    }

    /// Press `key` (`ArrowDown`) in the filter (`"filter"`) or in the list (`"list"`).
    ///
    /// # Errors
    /// The target is absent.
    pub async fn press_key(&self, target: &str, key: &str) -> crate::Result<()> {
        let part = if target == "filter" {
            "tree-filter"
        } else {
            "tree-list"
        };
        let v = self.at(&[Q::part(part)]).eval(&format!("(e) => (e.dispatchEvent(new KeyboardEvent('keydown', {{key: {}, bubbles: true}})), true)", js::lit(key))).await?;
        if v.as_bool() == Some(true) {
            Ok(())
        } else {
            Err(format!(
                "ui step `tree({}).press_key({target}, {key})` failed: it is absent",
                self.cell
            )
            .into())
        }
    }

    /// Whether the page's focus is the list (inside the view's own root).
    ///
    /// # Errors
    /// The page's.
    pub async fn list_focused(&self) -> crate::Result<bool> {
        Ok(self
            .at(&[Q::part("tree-list")])
            .eval("(e) => e.getRootNode().activeElement === e")
            .await?
            .as_bool()
            == Some(true))
    }

    /// Whether some row is the cursor.
    ///
    /// # Errors
    /// The page's.
    pub async fn has_cursor(&self) -> crate::Result<bool> {
        let v = self.ui.run("tree.cursor", &format!("opt(() => all({}).some(r => (r.dataset.flags || '').split(' ').includes('cur'))) === true", js::path(&[Q::of(&self.cell, "frame").css(), "[data-part^=\"tree-row:\"]".to_string()]))).await?;
        Ok(v.as_bool() == Some(true))
    }

    /// A click on `row`; with `modifier` a ⌘-click on macOS and a Ctrl-click elsewhere (the tree's own rule).
    ///
    /// # Errors
    /// The row is absent.
    pub async fn click_row(row: &Part<'_>, modifier: bool) -> crate::Result<()> {
        let v = row
            .eval(&format!(
                "(el) => {{ const m = /Mac|iPhone|iPad/.test(navigator.platform); el.dispatchEvent(new MouseEvent('click', {{bubbles: true, cancelable: true, ctrlKey: {modifier} && !m, metaKey: {modifier} && m}})); return true; }}"
            ))
            .await?;
        if v.as_bool() == Some(true) {
            Ok(())
        } else {
            Err("ui step `tree click_row` failed: the row is absent".into())
        }
    }

    /// Whether the previewer in this cell's frame shows text with `needle`.
    ///
    /// # Errors
    /// The page's.
    pub async fn preview_has(&self, needle: &str) -> crate::Result<bool> {
        Ok(self
            .ui
            .preview_text(&self.cell)
            .await?
            .is_some_and(|t| t.contains(needle)))
    }

    /// Whether the cell holds any row at all (the view lists something).
    ///
    /// # Errors
    /// The page's.
    pub async fn lists_anything(&self) -> crate::Result<bool> {
        Ok(self
            .ui
            .run(
                "tree.lists_anything",
                &format!(
                    "opt(() => all({}).length > 0) === true",
                    js::path(&[
                        Q::of(&self.cell, "frame").css(),
                        "[data-part^=\"tree-row:\"]".to_string()
                    ])
                ),
            )
            .await?
            .as_bool()
            == Some(true))
    }
}
