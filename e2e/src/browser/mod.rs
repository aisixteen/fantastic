//! THE BROWSER HARNESS (#779 wave 5a): the canvas and home runners and the fixtures
//! every browser probe shares, over the CDP client in [`crate::cdp`].
//!
//! * [`builds`] — the product build under one lock, the throwaway home;
//! * [`canvas`] — `runners/canvas.py` (E19): the host, `host_call`, the disk readers, the scenario;
//! * [`rig`] — `_lib/canvas_live.py`: the rig every canvas test shares, the chat helpers;
//! * [`canvas_user`] — `runners/canvas_user.py` (E21);
//! * [`home`], [`home_live`] — `runners/home.py` (E24) and `_lib/home_live.py`;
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
pub mod host_proc;
pub mod host_view;
pub mod ordered_checks;
pub mod rig;
pub mod term_probe;
