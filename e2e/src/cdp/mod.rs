//! THE CHROME DEVTOOLS CLIENT (#779 wave 5a): our own small CDP client over
//! tokio-tungstenite — no browser crate (owner decision). It ports `helpers/chrome.py`
//! (the launcher with its failure evidence) and the `Page` / `attach` pair of
//! `runners/canvas.py`.
//!
//! * [`chrome`] — [`chrome::Chrome`]: one Chrome the harness started, its debugging
//!   port, and the file that keeps its output;
//! * [`page`] — [`page::Page`]: one attached page target. Every call waits for its own
//!   reply, bounded; console errors and uncaught exceptions are collected for the
//!   verdict.

pub mod chrome;
pub mod page;

pub use chrome::{Chrome, DESKTOP_POINTER, MAC_CHROME};
pub use page::{attach, Page, Rect, EXPR_SHOWN, REPLY_S};
