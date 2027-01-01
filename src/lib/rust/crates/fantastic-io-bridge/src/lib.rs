//! fantastic-io-bridge — the IO base. A **shared library, NOT a bundle** (no agent,
//! no entry point) for the WIRE legs (`ws_bridge`, `relay_connector`, `web_ws`,
//! `web_rest`): the inbound hand-in (a frame becomes the leg's own call, judged by
//! the leg's `can` lines alone), the frame codec, permessage-deflate, and the TLS of a
//! connection an agent dials.

pub mod codec;
pub mod inbound;
pub mod leg;
pub mod tls;
pub mod ws_deflate;

#[cfg(test)]
mod tests;
