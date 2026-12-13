//! THE SET-UP FLOWS (#932): making an AI (a chat and its provider), the saved set-ups, the
//! keys, the set-up page's records and the root AI. A library the TUI's panels, the canvas
//! backend and the CLI (`recipe.rs`) call as code, on [`fantastic_host::Host`]. It adds no
//! agent, no verb and no grant: each call is the caller's own, made through the host.

pub mod ai;
pub mod keys;
pub mod root_ai;
pub mod saved;
pub mod setup;
pub mod wizard;

#[cfg(any(test, feature = "test-support"))]
pub mod testing;

/// The canvas node the shell's flows name: the blueprint's main canvas, whose record names
/// the chats' store, the system block and the person.
pub const CANVAS_NODE_ID: &str = "canvas_root";
