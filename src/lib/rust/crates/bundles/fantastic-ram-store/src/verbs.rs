//! The verbs `ram_store` declares (issue #642): the memory-store verbs of
//! [`fantastic_memory_rows::verbs`].

pub use fantastic_memory_rows::verbs::{
    Append, AppendRow, CopyRows, Dump, GetBytes, Inject, Order, Prune, PutBytes, Read, Search,
    StoreTables,
};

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
}
