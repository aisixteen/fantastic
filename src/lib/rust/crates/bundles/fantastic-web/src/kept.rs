//! A FILE THE BROWSER KEEPS (#1514). A file goes out with the tag of its bytes (`ETag`) and
//! `Cache-Control: private, no-cache`: the browser keeps it and asks again each time, naming the
//! tag it holds (`If-None-Match`). The same bytes are `304` with no body; other bytes are sent.
//! The tag is the content's own, so nothing has to be told when a file changes.

use axum::http::{header, HeaderMap, HeaderName};
use sha2::{Digest, Sha256};

/// A file over this many bytes is streamed as it is read and carries no tag.
pub(crate) const MAX: u64 = 8 * 1024 * 1024;

/// The tag of bytes that come in pieces.
#[derive(Default)]
pub(crate) struct Tag(Sha256);

impl Tag {
    pub(crate) fn add(&mut self, piece: &[u8]) {
        self.0.update(piece);
    }

    /// The tag as the header spells it, quotes included.
    pub(crate) fn done(self) -> String {
        let hex: String = self
            .0
            .finalize()
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("\"{hex}\"")
    }
}

pub(crate) fn tag_of<'a>(pieces: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut t = Tag::default();
    pieces.into_iter().for_each(|p| t.add(p));
    t.done()
}

/// The request names `tag` among the ones its browser holds. A weak one (`W/"…"`, as a proxy on the
/// way may make it) is the same tag.
pub(crate) fn has(asked: &HeaderMap, tag: &str) -> bool {
    asked
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|t| t == "*" || t.strip_prefix("W/").unwrap_or(t) == tag)
}

pub(crate) fn headers(tag: &str) -> [(HeaderName, String); 2] {
    [
        (header::ETAG, tag.to_string()),
        (header::CACHE_CONTROL, "private, no-cache".to_string()),
    ]
}
