//! The fields a `kernel_state.tools` agent's record carries, beside the ones every
//! record has (issue #642). The ROOT's record is the one a product seeds with its own
//! fields (`workdir`, a blueprint's root fields, …), so it is marked OPEN: any field
//! is accepted.

use schemars::JsonSchema;
use serde::Deserialize;

/// The loader's own record fields (the record is open: a product's root fields ride it).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {
    /// A SESSION loader serves a sub-namespace: its disk folder (`@state`, `@self`, or a path); absent, its own address.
    pub root: Option<String>,
    /// `false` runs no auto-flush loop: the loader serves only the verbs.
    pub watch: Option<bool>,
    /// On the root: `true` keeps a bare `fantastic-cli` run alive as a daemon serving its
    /// agents until stopped; absent or `false`, it boots nothing and exits.
    pub daemon: Option<bool>,
    /// The `file_bridge` in its own tree that persists its records (its `root` is the
    /// loader's folder); absent, its records stay in RAM.
    #[schemars(length(min = 1))]
    pub store_id: Option<String>,
    /// The web host that serves the tree's pages (an agent id): the one HTTP/WS listener a
    /// shell sets `--port`/`--host` on before it boots.
    #[schemars(length(min = 1))]
    pub web_id: Option<String>,
    /// On the root: `false` makes every create go by a create line naming the bundle, even an agent's create under itself (position creates nothing then); absent or `true`, an agent creates anything under itself. A product sets it in its blueprint's `root:`.
    pub position_creates: Option<bool>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record, open);
