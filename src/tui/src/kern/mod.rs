//! THE KERNEL, HOSTED IN THIS PROCESS.
//!
//! There is no transport. This shell links the rust kernel crate, boots it over
//! the directory it was launched in, and dispatches by calling it. No port, no
//! pid, no socket, no request and no reply — the terminal is an agent on the same
//! spine as everything else, and `host` is how it reaches that spine.

pub mod cps;
pub mod mcp_config;
pub mod orient;
pub mod prompt;
pub mod root_ai;
pub mod backend;
pub mod starter;
pub use fantastic_agents as agents;
pub mod host;
pub use fantastic_kernels as kernels;
pub mod keys;
pub mod model;
pub mod runner;
pub mod setup;
pub mod setup_agent;
pub use fantastic_sidebar as sidebar;
pub mod saved;
pub mod wizard;
pub mod term_watch;
pub mod user_store;
pub mod terminal;
pub mod web;
