//! THE BROWSER HARNESS (#779 wave 5a): the canvas runners and the fixtures every browser
//! probe shares, over the CDP client in [`crate::cdp`].
//!
//! * [`builds`] — the product build under one lock, the throwaway home;
//! * [`canvas`] — the canvas scenario (E19): the host, the canvas's `web_call`, the disk readers;
//! * [`rig`] — the canvas rig every canvas test shares: placing, panels, the chat helpers;
//! * [`canvas_user`] — the canvas user scenario (E21);
//! * the wave 5b pieces: [`host_proc`] (the process guard), [`ordered_checks`] (the checks and
//!   the verdict tail), [`export_probe`], [`term_probe`], [`import_cli`] (`fantastic import`, E132).

pub mod blueprint;
pub mod builds;
pub mod canvas;
pub mod canvas_user;
pub mod dev_surface;
pub mod export_live;
pub mod export_probe;
pub mod kiosk;
pub mod host_proc;
pub mod host_view;
pub mod import_cli;
pub mod ordered_checks;
pub mod rig;
pub mod term_probe;
