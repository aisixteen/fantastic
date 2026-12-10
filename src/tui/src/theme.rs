//! EVERY colour and EVERY glyph, from ONE place: the values live in `theme_gen`
//! and are re-exported here.
//!
//! What this file adds is everything that is a judgement rather than a value:
//! which glyph a `Mark` takes, which hue a `Closure` takes, what a style
//! composes to.
//!
//! Dark, always. The canvas is opaque black (`chrome::fill_black` runs first on
//! every frame) so the shell looks identical on a light or dark terminal.

use ratatui::style::{Color, Modifier, Style};

pub use crate::theme_gen::*;

// ── roles ────────────────────────────────────────────────────────────────────
// A ROLE is a judgement about which palette entry a thing takes, so it lives here
// and not in the spec: the spec says what magenta IS, this says that a section
// heading is the one that wears it. One value, two names, and the name that can
// change is this one.

/// A section heading inside a panel.
pub const LABEL: Color = ACCENT;
/// The line the cursor is on.
pub const SELECT: Color = ACCENT_HI;
/// Nothing in flight. Deliberately the same grey as ordinary secondary text:
/// idle is the absence of news, not news.
pub const IDLE: Color = DIM;

// ── styles ───────────────────────────────────────────────────────────────────

pub fn prompt() -> Style {
    Style::default().fg(PROMPT).add_modifier(Modifier::BOLD)
}

