//! Recursive `Agent` substrate + `Kernel` shared context.
//!
//! Stable surface: `send`, `emit`, `watch`, `create`/`delete`/`update`,
//! `reflect`, on-disk state-folder layout. One runtime is active per
//! state folder at a time, locked by `<state>/lock.yaml`. Agents whose
//! bundle isn't installed in this runtime are skipped + logged at boot.
//!
//! ## Sub-phase A scope (current commit)
//!
//! - [`agent::Agent`] + [`agent::AgentId`] + [`agent::AgentRecord`]
//! - [`kernel::Kernel`] context (agents/inboxes/state subs/root)
//! - [`bundle::Bundle`] trait + [`bundle::BundleRegistry`]
//! - [`persistence`] load/persist with weak-load skip+log
//! - [`lock`] PID-keyed state-folder lock
//! - [`errors::KernelError`]
//!
//! Sub-phase B (next commit) adds the verb dispatch path (`send`,
//! `emit`, fanout, watch, cascade delete, reflect output) and the
//! `_current_sender` task-local.

#![deny(missing_docs)]

// the macros below name this crate by its own name, in it as in a dependent one
extern crate self as fantastic_kernel;

pub mod agent;
pub mod authz;
pub mod bootstrap;
pub mod bundle;
pub mod call_guard;
pub mod declared;
pub mod docs;
pub mod errors;
pub mod executions;
pub mod inbox;
pub mod inherit;
pub mod inquiry;
pub mod jsonsafe;
pub mod kernel;
pub mod ledger;
pub mod lifecycle;
pub mod lock;
pub mod outcome;
pub mod paging;
pub mod peers;
pub mod persistence;
pub mod reflect;
pub mod refusal;
pub mod rows;
pub mod secret;
pub mod send;
pub mod state;
pub mod storage;
mod sys;
pub mod tasks;
pub mod texts;
pub mod typing;
pub mod verbs;
pub mod yaml_io;

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_support;

/// One diagnostic line on stderr; a write that fails (the reader of the pipe is
/// gone) is ignored. `eprintln!` panics on a closed pipe, and the daemon's logs
/// come from any task, so every daemon log goes through this.
#[macro_export]
macro_rules! elog {
    ($($arg:tt)*) => {{
        let _ = ::std::io::Write::write_fmt(
            &mut ::std::io::stderr(),
            ::std::format_args!("{}\n", ::std::format_args!($($arg)*)),
        );
    }};
}

pub use agent::{Agent, AgentId, AgentRecord, RESERVED_RECORD_KEYS};
pub use bundle::{Bundle, BundleError, BundleRegistry, Handler, Reply};
pub use errors::{KernelError, KernelResult};
pub use lifecycle::AskerCreate;
pub use kernel::{
    Kernel, StateSubscriber, SubscriberToken, SELF_PLACEHOLDER,
    STATE_PLACEHOLDER,
};
pub use bytes::Bytes;
pub use outcome::{body_at, Blob, Item, Outcome, ReplyTo, Status, Step};
pub use paging::page;
pub use peers::{PeerAnswer, PeerEmitFuture, PeerReply, PeerRoute};
pub use refusal::{error_text, is_refused, not_here, refusal, refusal_hint, unknown_agent};
pub use rows::{Row, RowStore, RowTail};
pub use secret::{current_secret, note_reply_secret};
pub use send::{current_origin, current_sender, Asker, Deferred};
pub use send::gate::Held;
pub use state::KernelState;
pub use storage::StorageMode;
pub use tasks::{current_killed, current_task, spawn_inherit, Inherited, TaskId, TaskTable, CURRENT_TASK};
pub use verbs::{DynRegistry, DynVerb, Parse, RecordDecl, Verb};

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: crate::texts::Texts =
    crate::texts::Texts::new(include_str!("res/schema.txt"));
