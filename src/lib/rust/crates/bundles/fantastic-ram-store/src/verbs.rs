//! The verbs `ram_store` declares (issue #642): the memory-store verbs of
//! [`fantastic_memory_rows::verbs`], and its renderer's `web_call`.

pub use fantastic_memory_rows::verbs::{
    Append, AppendRow, CopyRows, Dump, GetBytes, Inject, Order, Prune, PutBytes, Read, Search, StoreTables,
};

/// The web side: its renderer's `agent.call(payload)`.
pub use fantastic_kernel::declared::web::WebCall;

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "append" => Append,
    "read" => Read,
    "search" => Search,
    "prune" => Prune,
    "inject" => Inject,
    "dump" => Dump,
    "put_bytes" => PutBytes,
    "get_bytes" => GetBytes,
    "copy" => CopyRows,
    "web_call" => WebCall,
}
