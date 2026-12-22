//! The row headers the kernel writes into a row's content, and their parser (#760): the
//! `[reply to …]` tag over a reply block ([`Batch::block`](super)), the `[from …]` line
//! over a peer's message, and the `[fold …]` mark over a fold.
//!
//! Their shapes are the grammar's `headers` group ([`Grammar::header`]): the writers here
//! write them, [`vouched`] and [`reply`] read them back, and no other crate holds a copy.
//! Each reader is ANCHORED: a pattern that matched mid-line would message a quoted example
//! inside a message into a fake link. Nothing guesses: a field the writer omits comes
//! back `None`, and the caller decides what that means.

use regex::Regex;

use crate::grammar::{Grammar, HEADERS};

/// A row id, as the store numbers its rows.
pub type RowId = i64;

/// `[from solver_1 · to solver_2, solver_3 · msg 412 · re 398]`
///
/// The kernel writes this from the dispatch's own origin, never from the sender's prose:
/// it is the one piece of authorship that cannot be forged. Only `from` is guaranteed;
/// `to`, `msg` and `re` appear when the payload carried them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Vouched {
    /// The sender, as the dispatch's origin names it.
    pub from: String,
    /// The recipients, when the payload named them.
    pub to: Vec<String>,
    /// The sending pass's message id.
    pub msg: Option<RowId>,
    /// The message this one answers.
    pub re: Option<RowId>,
    /// Byte offset just past the header, so a head can skip it.
    pub end: usize,
}

/// `[reply to 4711 · notes read · "title" · ↑4660 · 1 of 2 in batch b7]`
///
/// `pid` is `-` when no dispatch happened, so it is an `Option`, never an unwrap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplyTag {
    /// The dispatched call's id; none for `-`.
    pub pid: Option<RowId>,
    /// The pid exactly as written (`-` when nothing dispatched): what a block is keyed on.
    pub token: String,
    /// The agent the call went to.
    pub target: String,
    /// The verb it ran.
    pub verb: String,
    /// The call's title, when it had one.
    pub title: Option<String>,
    /// The `↑<message>` link: what makes an incoming reply a child rather than a root.
    pub up: Option<RowId>,
    /// This reply's place in its batch: `k of M`.
    pub batch: Option<(u32, u32)>,
    /// Byte offset just past the tag.
    pub end: usize,
}

/// The readers of one grammar's `[from …]` and `[reply to …]` headers, built when the set
/// loads ([`Shapes::build`]).
#[derive(Debug, Clone)]
pub struct Shapes {
    vouched: Regex,
    reply: Regex,
}

impl Shapes {
    /// The readers for `headers`, in [`HEADERS`] order.
    ///
    /// # Panics
    /// A pattern built from escaped entries is refused by `regex`: the load checked each
    /// entry, so this does not happen.
    pub(crate) fn build(headers: &[String; 14]) -> Self {
        let h = |id: &str| {
            regex::escape(&headers[HEADERS.iter().position(|k| *k == id).expect("a header id")])
        };
        let (dot, close) = (h("dot"), h("close"));
        let vouched = format!(
            r"^{from}(?P<from>[^\s{dot}{close}]+)(?: {dot} {to}(?P<to>[^{dot}{close}]+))?(?: {dot} {msg}(?P<msg>\d+))?(?: {dot} {re}(?P<re>\d+))?{close}",
            from = h("from"),
            to = h("to"),
            msg = h("msg"),
            re = h("re"),
        );
        let reply = format!(
            r#"^{reply}(?P<pid>\S+) {dot} (?P<target>\S+) (?P<verb>[^{close}\s]+)(?: {dot} "(?P<title>[^"]*)")?(?: {dot} {up}(?P<up>\S+?))?(?: {dot} (?P<n>\d+) {of} (?P<m>\d+) {batch} (?P<b>\S+?)(?: {dot} \d+ {left})?)?{close}"#,
            reply = h("reply"),
            up = h("up"),
            of = h("of"),
            batch = h("batch"),
            left = h("left"),
        );
        Self {
            vouched: Regex::new(&vouched).expect("vouched pattern"),
            reply: Regex::new(&reply).expect("reply pattern"),
        }
    }
}

/// The `[from …]` header opening `content`, in `g`'s shapes.
#[must_use]
pub fn vouched(g: &Grammar, content: &str) -> Option<Vouched> {
    let c = g.shapes().vouched.captures(content)?;
    Some(Vouched {
        from: c.name("from")?.as_str().to_string(),
        to: c
            .name("to")
            .map(|m| {
                m.as_str()
                    .split(", ")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        msg: c.name("msg").and_then(|m| m.as_str().parse().ok()),
        re: c.name("re").and_then(|m| m.as_str().parse().ok()),
        end: c.get(0)?.end(),
    })
}

/// The `[reply to …]` tag opening `content`, in `g`'s shapes.
#[must_use]
pub fn reply(g: &Grammar, content: &str) -> Option<ReplyTag> {
    let c = g.shapes().reply.captures(content)?;
    Some(ReplyTag {
        // "-" when nothing dispatched: absent, not zero.
        pid: c.name("pid").and_then(|m| m.as_str().parse().ok()),
        token: c.name("pid")?.as_str().to_string(),
        target: c.name("target")?.as_str().to_string(),
        verb: c.name("verb")?.as_str().to_string(),
        title: c.name("title").map(|m| m.as_str().to_string()),
        up: c.name("up").and_then(|m| m.as_str().parse().ok()),
        batch: match (c.name("n"), c.name("m")) {
            (Some(n), Some(m)) => Some((n.as_str().parse().ok()?, m.as_str().parse().ok()?)),
            _ => None,
        },
        end: c.get(0)?.end(),
    })
}

/// Every reply tag in `content`, wherever it stands (a row may open with other text).
#[must_use]
pub fn replies(g: &Grammar, content: &str) -> Vec<ReplyTag> {
    content
        .match_indices(g.header("reply"))
        .filter_map(|(at, _)| reply(g, &content[at..]))
        .collect()
}

/// One message into its reply blocks. A message with no tag is one block.
///
/// Hand-scanned rather than a regex split: the boundary is a look-ahead (a blank line
/// FOLLOWED BY a tag) and `regex` has no look-around by design. Each candidate boundary is
/// confirmed by parsing the tag that follows, so a blank line inside a body never splits a
/// block.
#[must_use]
pub fn blocks<'a>(g: &Grammar, content: &'a str) -> Vec<&'a str> {
    let mark = format!("\n\n{}", g.header("reply"));
    let mut out = Vec::new();
    let (mut start, mut search) = (0usize, 0usize);
    while let Some(rel) = content[search..].find(&mark) {
        let at = search + rel;
        let cut = at + 2; // keep the tag with the block it heads
        if reply(g, &content[cut..]).is_some() {
            out.push(&content[start..at]);
            start = cut;
        }
        search = cut;
    }
    out.push(&content[start..]);
    out
}

/// The opener of a fold's mark (`[fold `).
#[must_use]
pub fn fold_open(g: &Grammar) -> &str {
    g.header("fold")
}

/// What a reply tag says about its call, without the pid: `<target> <verb> · "<title>"`.
#[must_use]
pub fn reply_what(g: &Grammar, target_verb: (&str, &str), title: Option<&str>) -> String {
    let mut what = format!("{} {}", target_verb.0, target_verb.1);
    if let Some(t) = title {
        what.push_str(&format!(" {} \"{t}\"", g.header("dot")));
    }
    what
}

/// A reply block's tag: `[reply to <pid> · <target> <verb> · "<title>" · ↑<answer> · k of
/// M in batch <b> · N still running]`. The title, the link and the batch place (`k`, `m`,
/// token, how many calls of the batch still run) are left off when absent, and so is a count
/// of none (#1308).
#[must_use]
pub fn reply_head(
    g: &Grammar,
    pid: &str,
    target_verb: (&str, &str),
    title: Option<&str>,
    up: Option<i64>,
    batch: Option<(usize, usize, &str, usize)>,
) -> String {
    let (dot, h) = (g.header("dot"), |id: &str| g.header(id));
    let mut tag = format!(
        "{}{pid} {dot} {}",
        h("reply"),
        reply_what(g, target_verb, title)
    );
    if let Some(u) = up {
        tag.push_str(&format!(" {dot} {}{u}", h("up")));
    }
    if let Some((k, m, token, left)) = batch {
        tag.push_str(&format!(
            " {dot} {k} {} {m} {} {token}",
            h("of"),
            h("batch")
        ));
        if left > 0 {
            tag.push_str(&format!(" {dot} {left} {}", h("left")));
        }
    }
    tag.push_str(h("close"));
    tag
}

/// A peer message's line: `[from <sender> · to a, b · msg N · re N · <tail…>]`. Only the
/// sender is always there; `tail` is what follows the parsed segments (a stream id, a
/// dead letter's note).
#[must_use]
pub fn from_head(
    g: &Grammar,
    sender: &str,
    to: &[String],
    msg: Option<i64>,
    re: Option<i64>,
    tail: &[String],
) -> String {
    let mut parts = vec![sender.to_string()];
    if !to.is_empty() {
        parts.push(format!("{}{}", g.header("to"), to.join(", ")));
    }
    if let Some(m) = msg {
        parts.push(format!("{}{m}", g.header("msg")));
    }
    if let Some(r) = re {
        parts.push(format!("{}{r}", g.header("re")));
    }
    parts.extend(tail.iter().cloned());
    format!(
        "{}{}{}",
        g.header("from"),
        parts.join(&format!(" {} ", g.header("dot"))),
        g.header("close")
    )
}

/// A fold's mark: `[fold <id> · <n> refs · L<level>] "<title>"`.
#[must_use]
pub fn fold_head(g: &Grammar, id: i64, refs: usize, level: i64, title: &str) -> String {
    let (dot, h) = (g.header("dot"), |id: &str| g.header(id));
    format!(
        "{}{id} {dot} {refs} {} {dot} {}{level}{} \"{title}\"",
        h("fold"),
        h("refs"),
        h("level"),
        h("close")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::sets::sets;

    #[test]
    fn vouched_only_from_is_guaranteed() {
        for g in sets() {
            let v = vouched(g, "[from solver_1]\nhello").unwrap();
            assert_eq!(v.from, "solver_1");
            assert!(v.to.is_empty());
            assert_eq!((v.msg, v.re), (None, None));
        }
    }

    #[test]
    fn vouched_to_is_comma_space_joined() {
        let v = vouched(
            Grammar::shipped(),
            "[from solver_1 · to solver_2, solver_3 · msg 412 · re 398]\ntext",
        )
        .unwrap();
        assert_eq!(v.to, vec!["solver_2", "solver_3"]);
        assert_eq!((v.msg, v.re), (Some(412), Some(398)));
    }

    #[test]
    fn vouched_must_be_anchored() {
        // A header QUOTED inside a message is not authorship.
        assert!(vouched(
            Grammar::shipped(),
            "the model wrote [from evil · msg 1] in its prose"
        )
        .is_none());
    }

    #[test]
    fn reply_tag_all_optional_segments() {
        let g = Grammar::shipped();
        let r = reply(
            g,
            r#"[reply to 4711 · notes read · "filler_0" · ↑4660 · 1 of 2 in batch b7]"#,
        )
        .unwrap();
        assert_eq!(
            (r.pid, r.target.as_str(), r.verb.as_str()),
            (Some(4711), "notes", "read")
        );
        assert_eq!(
            (r.title.as_deref(), r.up, r.batch),
            (Some("filler_0"), Some(4660), Some((1, 2)))
        );
        let bare = reply(g, "[reply to 12 · notes read]").unwrap();
        assert_eq!((bare.title, bare.up, bare.batch), (None, None, None));
    }

    #[test]
    fn reply_tag_pid_dash_is_absent_not_zero() {
        let r = reply(Grammar::shipped(), "[reply to - · notes read]").unwrap();
        assert_eq!(r.pid, None, "a dash means nothing dispatched, not pid 0");
    }

    #[test]
    fn blocks_split_a_multi_reply_message() {
        let g = Grammar::shipped();
        let message = "[reply to 1 · notes read]\nbody one\n\n[reply to 2 · notes read]\nbody two";
        let b = blocks(g, message);
        assert_eq!(b.len(), 2);
        assert!(b[1].starts_with("[reply to 2"));
        assert_eq!(blocks(g, "just prose\n\nwith a paragraph").len(), 1);
    }

    /// The verb ends at the tag's own bracket, never one carried in by a JSON body; a tag
    /// with no ` · ` after its pid is no tag.
    #[test]
    fn the_verb_stops_at_the_tags_own_bracket_not_the_bodys() {
        let g = Grammar::shipped();
        let r = reply(
            g,
            "[reply to notes:aa \u{b7} notes reflect]\nverbs=[\"read\"]  root=.",
        )
        .unwrap();
        assert_eq!((r.target.as_str(), r.verb.as_str()), ("notes", "reflect"));
        let r = reply(
            g,
            "[reply to notes:aa \u{b7} notes reflect \u{b7} 2 of 3 in batch ab12]\nv=[\"x\"]",
        )
        .unwrap();
        assert_eq!((r.verb.as_str(), r.batch), ("reflect", Some((2, 3))));
        assert!(reply(g, "[reply to a:1 notes reflect]").is_none());
        assert!(reply(g, "no tag here").is_none());
    }

    #[test]
    fn reply_what_is_the_tag_without_its_pid() {
        for g in sets() {
            assert_eq!(
                reply_what(g, ("notes", "read"), Some("t")),
                "notes read \u{b7} \"t\""
            );
            assert_eq!(reply_what(g, ("notes", "read"), None), "notes read");
        }
    }

    /// What the writers write, the readers read back: under the shipped set and under set B
    /// (the same shapes, the reader built from the set's own entries).
    #[test]
    fn what_is_written_reads_back() {
        for g in sets() {
            let head = reply_head(
                g,
                "4711",
                ("notes", "read"),
                Some("t"),
                Some(4660),
                Some((1, 2, "b7", 0)),
            );
            assert_eq!(
                head,
                r#"[reply to 4711 · notes read · "t" · ↑4660 · 1 of 2 in batch b7]"#
            );
            let r = reply(g, &head).unwrap();
            assert_eq!(
                (r.pid, r.title.as_deref(), r.up, r.batch, r.end),
                (Some(4711), Some("t"), Some(4660), Some((1, 2)), head.len())
            );
            // calls of the batch still running are counted at its end
            let head = reply_head(
                g,
                "4711",
                ("notes", "read"),
                None,
                Some(4660),
                Some((2, 3, "b7", 1)),
            );
            assert_eq!(
                head,
                "[reply to 4711 · notes read · ↑4660 · 2 of 3 in batch b7 · 1 still running]"
            );
            let r = reply(g, &format!("{head}\nbody")).unwrap();
            assert_eq!(
                (r.up, r.batch, r.end),
                (Some(4660), Some((2, 3)), head.len())
            );
            let from = from_head(
                g,
                "solver_1",
                &["a".to_string(), "b".to_string()],
                Some(412),
                Some(398),
                &[],
            );
            assert_eq!(from, "[from solver_1 · to a, b · msg 412 · re 398]");
            let v = vouched(g, &from).unwrap();
            assert_eq!(
                (v.from.as_str(), v.to, v.msg, v.re, v.end),
                (
                    "solver_1",
                    vec!["a".to_string(), "b".to_string()],
                    Some(412),
                    Some(398),
                    from.len()
                )
            );
            assert_eq!(
                fold_head(g, 8132, 8, 1, "t"),
                "[fold 8132 · 8 refs · L1] \"t\""
            );
        }
    }

    /// A set that writes the headers otherwise reads its own back and none of the shipped.
    #[test]
    fn the_readers_follow_the_sets_entries() {
        let mut root: serde_json::Value = serde_json::from_str(crate::grammar::SHIPPED).unwrap();
        root["headers"]["reply"] = "<re ".into();
        root["headers"]["close"] = ">".into();
        root["headers"]["dot"] = "|".into();
        let g = Grammar::load(&root.to_string()).unwrap();
        let head = reply_head(&g, "7", ("notes", "read"), None, Some(3), None);
        assert_eq!(head, "<re 7 | notes read | ↑3>");
        assert_eq!(reply(&g, &head).unwrap().up, Some(3));
        assert!(reply(&g, "[reply to 7 · notes read]").is_none());
    }
}
