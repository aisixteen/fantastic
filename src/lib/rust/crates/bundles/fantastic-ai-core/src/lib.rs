//! The `ai_chat.tools` bundle: the AI chat of [`fantastic_ai`] registered under its
//! handler module, with the renderer the page mounts in the chat's frame. The agent's
//! work (memory, folds, passes, routes) is the library's ([`fantastic_ai::chat`]).

#![deny(missing_docs)]
#![recursion_limit = "256"]

pub mod chat_bundle;

#[cfg(any(test, feature = "test-support"))]
mod pair;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use pair::pair_chat;

#[cfg(test)]
mod tests_renderer;
