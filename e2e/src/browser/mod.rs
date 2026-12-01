//! THE BROWSER HARNESS (#779 wave 5a): the canvas and home runners and the fixtures
//! every browser probe shares, over the CDP client in [`crate::cdp`].
//!
//! * [`builds`] — the product build under one lock, the throwaway home;
//! * [`canvas`] — the canvas rig (E19): the host, `host_call`, the disk readers, the scenario;
//! * [`rig`] — the canvas rig: the rig every canvas test shares, the chat helpers;
//! * [`canvas_user`] — the canvas rig (E21);
//! * [`home`], [`home_live`] — the canvas rig (E24) and the canvas rig;
//! * the wave 5b pieces: [`host_proc`] (the process guard), [`ordered_checks`] (the checks and
//!   the verdict tail), [`export_probe`], [`home_native`], [`term_probe`].

pub mod blueprint;
pub mod builds;
pub mod canvas;
pub mod canvas_user;
pub mod dev_surface;
pub mod export_live;
pub mod export_probe;
pub mod home;
pub mod home_live;
pub mod home_native;
pub mod kiosk;
pub mod host_proc;
pub mod host_view;
pub mod ordered_checks;
pub mod rig;
pub mod term_probe;
