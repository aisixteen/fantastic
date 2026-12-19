//! The fields a durable memory store agent's record carries, beside the ones every
//! record has (issue #642).

use schemars::JsonSchema;
use serde::Deserialize;

/// How hard a write is pushed to the disk. Absent: `normal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Synchronous {
    /// The file is synced at WAL checkpoints (SQLite `synchronous=NORMAL`).
    Normal,
    /// The file is synced at every commit (SQLite `synchronous=FULL`): a committed write survives a power loss or OS crash.
    Full,
}

/// A SQLite store's own record fields.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {
    /// The database file: relative to the work folder (or `@state/…`, `@self/…`), never absolute and never climbing out with `..`.
    #[schemars(
        length(min = 1),
        regex(
            pattern = r"^(?:[^./\s][^/]*|\.|\.[^./][^/]*|\.\.[^/]+)(?:/+(?:[^./][^/]*|\.|\.[^./][^/]*|\.\.[^/]+))*/*$"
        )
    )]
    pub path: String,
    /// The SQLite files the `query` verb may read, each with the same rules as `path` (relative to the work folder or `@state/…`, `@self/…`; never absolute, never climbing out with `..`). Absent or empty: none.
    #[schemars(inner(
        length(min = 1),
        regex(
            pattern = r"^(?:[^./\s][^/]*|\.|\.[^./][^/]*|\.\.[^/]+)(?:/+(?:[^./][^/]*|\.|\.[^./][^/]*|\.\.[^/]+))*/*$"
        )
    ))]
    pub query_allow: Option<Vec<String>>,
    /// How hard a write is pushed to the disk: `normal` (default) or `full`; never off.
    pub synchronous: Option<Synchronous>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
