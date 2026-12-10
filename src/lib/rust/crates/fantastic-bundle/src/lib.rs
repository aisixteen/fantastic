//! The text formats every bundle shares: the quoted form of a value in a refusal
//! (`quote_str`), the JSON text of a reflect or a persisted record (`py_json_dumps`),
//! an OS error's text, and the whitespace, line and path helpers. A bundle that
//! needs one takes it from here, so there is ONE spelling of each, pinned by the
//! vectors in `tests.rs`.

#![deny(missing_docs)]

mod json;
mod oserror;
pub mod path;
mod realpath;
mod repr;
mod sys;
mod text;
mod unicode;
mod unicode_tables;

pub use json::{py_json_dumps, py_json_dumps_len};
pub use oserror::{
    errno_of, io_error_str, os_error_class, os_error_str, os_error_str2, strerror,
    utf8_decode_error_str,
};
pub use path::Step;
pub use realpath::{as_posix, is_absolute, realpath};
pub use repr::{py_float_repr, quote_str, py_repr_value, py_type_name};
pub use text::{py_split_whitespace, py_splitlines, py_strip};
pub use unicode::{is_alnum, is_printable, is_space};

#[cfg(test)]
mod tests;
