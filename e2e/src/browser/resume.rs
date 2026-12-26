//! A VIEW THAT LOST ITS LIVE EVENTS (#1251): what it shows once the page's socket came back,
//! once the server said it dropped events, and once its cell was closed and shown again.
//!
//! Each view of the page draws from a view-model that reads its agent again on a reconnect and
//! on `events_dropped` (`ctx.page.onReconnect`), and is made anew when its frame mounts again.
//! [`resumes`] plays the three on one cell: every time the agent is changed from OUTSIDE the
//! page (a call on the rig's own socket) while the page cannot hear of it, and the view must
//! show the change with no new event.

use super::rig::Rig;
use crate::cdp::Page;
use crate::ui::Ui;
use serde_json::json;
use std::future::Future;

/// How long the page's next sockets fail after [`cut`]: the page retries on its own.
pub const BLOCK_MS: u64 = 3000;
/// How long a view gets to show a change it must read by itself.
const SHOW_S: f64 = 15.0;

/// From here on `window.__ws` is the socket the page last sent on.
const HOOK_JS: &str = "(() => { if (!window.__wsHook) { window.__wsHook = 1; const o = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { window.__ws = this; return o.call(this, d); }; } })()";

/// Close the page's socket at once; the sockets it opens in the next `BLOCK` ms fail. False
/// when the page has sent on no socket since [`hook`].
const CUT_JS: &str = "(() => { if (!window.__ws) return false; const O = window.__WS0 || (window.__WS0 = WebSocket); window.__blockUntil = Date.now() + BLOCK; window.WebSocket = function (u, p) { return Date.now() < window.__blockUntil ? new O('ws://127.0.0.1:1/x') : new O(u, p); }; window.WebSocket.prototype = O.prototype; window.WebSocket.OPEN = 1; window.__old = window.__ws; window.__ws.close(); return true; })()";

/// The page's socket is still down: the block has not run out.
const DOWN_JS: &str = "Date.now() < window.__blockUntil && window.__old.readyState !== 1";

/// A new socket of the page is open.
const BACK_JS: &str = "window.__ws && window.__ws !== window.__old && window.__ws.readyState === 1";

/// From here the page's socket hands on no event of an agent (replies and settles still come).
/// False when the page has sent on no socket since [`hook`].
const DEAF_JS: &str = "(() => { const s = window.__ws; if (!s || s.readyState !== 1) return false; window.__deaf = { s, keep: s.onmessage }; s.onmessage = (e) => { try { const m = JSON.parse(e.data); if (m.type === 'event' && m.src) return; } catch (x) {} window.__deaf.keep(e); }; return true; })()";

/// The socket hands events on again, and the page gets the notice the server sends when it
/// dropped events.
const NOTICE_JS: &str = "(() => { const d = window.__deaf; if (!d) return false; d.s.onmessage = d.keep; window.__deaf = null; d.keep({ data: JSON.stringify({ type: 'event', payload: { type: 'events_dropped' } }) }); return true; })()";

fn cut_js(block_ms: u64) -> String {
    CUT_JS.replace("BLOCK", &block_ms.to_string())
}

/// Start following the page's socket: [`cut`] and [`deafen`] act on the one it sends on next.
///
/// # Errors
/// The page's.
pub async fn hook(pg: &Page) -> crate::Result<()> {
    pg.js(HOOK_JS).await?;
    Ok(())
}

/// Cut the page's socket; its next sockets fail for [`BLOCK_MS`].
///
/// # Errors
/// The page sent on no socket since [`hook`], or the page's.
pub async fn cut(pg: &Page) -> crate::Result<()> {
    if pg.js_true(&cut_js(BLOCK_MS)).await? {
        Ok(())
    } else {
        Err("resume::cut: the page sent on no socket since the hook".into())
    }
}

/// Whether the page's socket is still down after [`cut`].
///
/// # Errors
/// The page's.
pub async fn down(pg: &Page) -> crate::Result<bool> {
    pg.js_true(DOWN_JS).await
}

/// Wait for the page's new socket, at most `secs`: whether it came.
///
/// # Errors
/// The page's.
pub async fn back(pg: &Page, secs: f64) -> crate::Result<bool> {
    pg.until_fn(secs, || async { pg.js_true(BACK_JS).await })
        .await
}

/// From here the page hears no agent's event, as when the server drops them.
///
/// # Errors
/// The page has no open socket it sent on since [`hook`], or the page's.
pub async fn deafen(pg: &Page) -> crate::Result<()> {
    if pg.js_true(DEAF_JS).await? {
        Ok(())
    } else {
        Err("resume::deafen: the page has no open socket it sent on since the hook".into())
    }
}

/// The page hears again and is told the server dropped events.
///
/// # Errors
/// [`deafen`] did not run, or the page's.
pub async fn notice(pg: &Page) -> crate::Result<()> {
    if pg.js_true(NOTICE_JS).await? {
        Ok(())
    } else {
        Err("resume::notice: the page was not deafened".into())
    }
}

/// What [`resumes`] found: each is true when the view showed the change it could not hear of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resumed {
    /// The change landed while the socket was down, and the view showed it once it was back.
    pub reconnect: bool,
    /// The change stayed unseen while its event was dropped, and the view showed it on the notice.
    pub dropped: bool,
    /// The frame went with the cell closed, and the view shown again showed the change.
    pub shown_again: bool,
}

impl Resumed {
    /// The three checks of `what` (a view's name), under `prefix` (`E155: r`): `<prefix>1`,
    /// `<prefix>2`, `<prefix>3`.
    #[must_use]
    pub fn named(&self, prefix: &str, what: &str) -> [(String, bool); 3] {
        [
            (
                format!("{prefix}1 the page's socket dropped and came back: {what} shows what changed while it was down"),
                self.reconnect,
            ),
            (
                format!("{prefix}2 the server dropped events: {what} shows what changed meanwhile"),
                self.dropped,
            ),
            (
                format!("{prefix}3 closed and shown again: {what} shows what changed while it was away"),
                self.shown_again,
            ),
        ]
    }
}

/// THE THREE on cell `cell` of `canvas`. `change(n)` makes the n-th change of the cell's agent
/// from outside the page (n from 1); `shown(n)` says whether the view shows n changes.
/// Change 1 is live (the page hears it: the view draws it, and the page's socket is known
/// from the read that follows); 2 lands while the socket is down; 3 while the page is deaf to
/// events; 4 while the cell is closed (the canvas's `hide`, then `show`).
///
/// # Errors
/// The live change was never drawn, a change's own error, or the page's.
pub async fn resumes<C, CF, S, SF>(
    rig: &Rig,
    pg: &Page,
    canvas: &str,
    cell: &str,
    change: C,
    shown: S,
) -> crate::Result<Resumed>
where
    C: Fn(usize) -> CF,
    CF: Future<Output = crate::Result<()>>,
    S: Fn(usize) -> SF,
    SF: Future<Output = crate::Result<bool>>,
{
    hook(pg).await?;
    change(1).await?;
    if !pg.until_fn(30.0, || shown(1)).await? {
        return Err(format!("{cell}: its view never drew a live change").into());
    }
    // the socket down, the change, the socket back: no event of the change can reach the page
    cut(pg).await?;
    change(2).await?;
    let while_down = down(pg).await?;
    let came = back(pg, 60.0).await?;
    let reconnect = while_down && came && pg.until_fn(SHOW_S, || shown(2)).await?;
    // deaf to events: the change stays unseen, then the notice makes the view read
    deafen(pg).await?;
    change(3).await?;
    let unseen = !pg.until_fn(0.9, || shown(3)).await?;
    notice(pg).await?;
    let dropped = unseen && pg.until_fn(SHOW_S, || shown(3)).await?;
    // closed: the frame goes, the view with it; shown again it is a view made anew
    let frame = Ui::new(pg).cell(cell);
    flag(rig, canvas, cell, "hide").await?;
    let went = pg
        .until_fn(10.0, || async { Ok(!frame.present().await?) })
        .await?;
    change(4).await?;
    flag(rig, canvas, cell, "show").await?;
    let shown_again = went && pg.until_fn(SHOW_S, || shown(4)).await?;
    Ok(Resumed {
        reconnect,
        dropped,
        shown_again,
    })
}

/// The canvas's `hide` or `show` of `cell`, as the frame's controls send it.
async fn flag(rig: &Rig, canvas: &str, cell: &str, verb: &str) -> crate::Result<()> {
    let r = rig
        .page_call(canvas, canvas, json!({"type": verb, "id": cell}))
        .await?;
    match r.get("error") {
        Some(e) => Err(format!("{canvas} {verb} {cell}: {e}").into()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cut_blocks_for_the_time_given() {
        let js = cut_js(3000);
        assert!(js.contains("Date.now() + 3000"), "{js}");
        assert!(!js.contains("BLOCK"), "{js}");
    }

    #[test]
    fn the_checks_are_named_by_prefix_and_view() {
        let r = Resumed {
            reconnect: true,
            dropped: false,
            shown_again: true,
        };
        let n = r.named("E1: r", "the store view");
        assert!(n[0].0.starts_with("E1: r1 ") && n[0].1);
        assert!(n[1].0.starts_with("E1: r2 ") && n[1].0.contains("the store view") && !n[1].1);
        assert!(n[2].0.starts_with("E1: r3 ") && n[2].1);
    }
}
