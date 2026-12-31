//! THE BROWSER HARNESS (#779 wave 5a): the canvas runners and the fixtures every browser
//! probe shares, over the CDP client in [`crate::cdp`].
//!
//! * [`builds`] — the product build under one lock, the throwaway home;
//! * [`canvas`] — the canvas scenario (E19): the host, the canvas's own verbs, the disk readers;
//! * [`rig`] — the canvas rig every canvas test shares: placing, panels, the chat helpers;
//! * [`canvas_user`] — the canvas user scenario (E21);
//! * the wave 5b pieces: [`host_proc`] (the process guard), [`ordered_checks`] (the checks and
//!   the verdict tail), [`export_probe`], [`term_probe`];
//! * [`page_hook`] — the debug page hook `window.__fantastic` (#922): state, in-place switches,
//!   and the release page guard;
//! * [`reset`] — the reset between the cases of a group (#925): what a case made deleted, the
//!   page's storage cleared, the other cases' cells hidden;
//! * [`resume`] — a view after its page lost the live events (#1251): the socket cut and back,
//!   dropped events, a cell closed and shown again;
//! * [`leg_views`] — the view of a connection (#1465, #1466): its rights, its sizes, its pictures.

pub mod builds;
pub mod canvas;
pub mod canvas_user;
pub mod dev_surface;
pub mod export_probe;
pub mod host_proc;
pub mod host_view;
pub mod kiosk;
pub mod leg_views;
pub mod ordered_checks;
pub mod page_hook;
pub mod reset;
pub mod resume;
pub mod rig;
pub mod small_view;
pub mod term_probe;
