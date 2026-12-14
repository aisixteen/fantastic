//! What a row's first line shows: the kernel's row headers (`[reply to …]`, `[from …]`)
//! read by the parser that sits next to their writer, `fantastic_ai::route::header`; the
//! shapes are the grammar's (#760), none is written here.

use fantastic_ai::grammar::Grammar;
use fantastic_ai::route::header::{blocks, reply, vouched};

/// The first non-empty line, with a vouched header skipped — what a line shows.
///
/// A BATCH is one row holding every reply of the batch, one block each. Its
/// first line alone read `[reply to 246 · files read_stream · 1 of 4 in batch
/// 241]`, as if the other three were missing; so a row of several reply blocks
/// is headed by all of them: `4 replies · files read_stream · files list · …`.
pub fn head_of(content: &str) -> String {
    let g = Grammar::shipped();
    let bs = blocks(g, content);
    if bs.len() > 1 {
        let calls: Vec<String> = bs
            .iter()
            .filter_map(|b| reply(g, b))
            .map(|r| format!("{} {}", r.target, r.verb))
            .collect();
        if calls.len() == bs.len() {
            return format!("{} replies · {}", calls.len(), calls.join(" · "));
        }
    }
    let rest = match vouched(g, content) {
        Some(v) => &content[v.end..],
        None => content,
    };
    rest.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_row_is_headed_by_every_reply_it_holds() {
        let row = "[reply to 246 · files read_stream · ↑241 · 1 of 2 in batch 241]\nA\n\n\
                   [reply to 247 · files list · ↑241 · 2 of 2 in batch 241]\nB";
        assert_eq!(head_of(row), "2 replies · files read_stream · files list");
        let one = "[reply to 234 · files list · ↑229]\nbody";
        assert_eq!(head_of(one), "[reply to 234 · files list · ↑229]", "a single reply is unchanged");
    }

    #[test]
    fn head_skips_the_vouched_header() {
        let h = head_of("[from ai · msg 9]\n\nCANDIDATE 586 — digit 1 is 5");
        assert_eq!(h, "CANDIDATE 586 — digit 1 is 5");
    }

    #[test]
    fn head_of_a_fold_is_its_mark() {
        let h = head_of("[fold 8132 · 8 refs · L1] \"t\"\nbody…");
        assert!(h.starts_with("[fold 8132"));
    }
}
