//! Per-character classes from fixed tables (`unicode_tables.rs`), so a character
//! class does not move with the Unicode version this Rust toolchain ships. The
//! tables hold Unicode 14 (the classes below as of that version).

use crate::unicode_tables::{ALNUM, NON_PRINTABLE, SPACE};

fn in_ranges(table: &[(u32, u32)], c: char) -> bool {
    let cp = c as u32;
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < cp {
                std::cmp::Ordering::Less
            } else if lo > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// A printable character: not in the categories Cc, Cf, Cs, Co, Cn, Zl, Zp, Zs,
/// except the ASCII space.
#[must_use]
pub fn is_printable(c: char) -> bool {
    !in_ranges(NON_PRINTABLE, c)
}

/// A whitespace character: bidirectional class WS, B or S, or category Zs — which
/// includes the separators U+001C..U+001F that `char::is_whitespace` leaves out.
#[must_use]
pub fn is_space(c: char) -> bool {
    SPACE.binary_search(&(c as u32)).is_ok()
}

/// A letter or a number: categories Lu, Ll, Lt, Lm, Lo, or a numeric type.
///
/// NOT rust's `char::is_alphanumeric()`, which also admits Other_Alphabetic
/// (U+093E DEVANAGARI VOWEL SIGN AA, U+0345 COMBINING GREEK YPOGEGRAMMENI,
/// U+24B6 CIRCLED LATIN CAPITAL LETTER A), so `<k_नाम>` and `<xⒶ>` are not tag names.
#[must_use]
pub fn is_alnum(c: char) -> bool {
    in_ranges(ALNUM, c)
}
