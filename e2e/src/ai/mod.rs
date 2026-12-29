//! THE MODEL-SIDE HARNESS (#779 wave 3a) — what a probe needs to put a MODEL in the
//! loop of a spawned kernel, and to score what it did.
//!
//! * [`backends`] — the plug: which model, reached how, and what it needs first;
//! * [`connect`] — create the AI pair, wire it, watch it; the human, a hand, a relay;
//! * [`drive`] — send the task and run until the chain ends, stalls, or trips;
//! * [`passes`] — an AI's passes followed off its own events, and the chain's end;
//! * [`transcript`] / [`memstore`] / [`wire`] — what the model said, read from its rows;
//! * [`proxy`] — the bounds and distinct-call progress;
//! * [`toolparse`] / [`grammar`] — the kernel's own call grammar, to read what it called;
//! * [`header`] — the row headers (`[reply to …]`, `[from …]`, `[fold …]`) read and written from the grammar resource;
//! * [`ctx_score`] / [`mem_probe`] — scoring a run, and the memory group's fixture;
//! * [`scenario`] — a shared scenario (`scenario.yaml`) played against the kernel;
//! * [`usage`] — the usage line a driven test prints, and the run's one table of them;
//! * [`sse`] — a raw wire to an inference endpoint.
//!
//! EVERYTHING IS ASYNC (#795): a send is acked, the chain is the AI's passes, and every
//! wait ends on an event or a deadline.

pub mod backends;
pub mod connect;
pub mod ctx_score;
pub mod drive;
pub mod forms;
pub mod grammar;
pub mod halt;
pub mod header;
pub mod mem_probe;
pub mod memstore;
pub mod passes;
pub mod proxy;
pub mod scenario;
pub mod sse;
pub mod toolparse;
pub mod transcript;
pub mod usage;
pub mod wire;
