//! THE ROW HEADERS the kernel writes (`[reply to …]`, `[from …]`, `[fold …]`), as the
//! harness reads and writes them (#760).
//!
//! The shapes are the product's `headers` group in `fantastic-ai/src/res/grammar.json`,
//! read from the same resource file [`super::grammar`] reads its think tags from. The
//! harness never links the product (its own workspace, `DESIGN.md`: a bug in the
//! kernel's codec must not pass on both sides of the wire), so the reader is this
//! module's own, built from the resource's entries — the way the product builds its own
//! — and no probe or helper holds a header literal. Each reader is ANCHORED to the start
//! of the text it is given: a header quoted mid-message is not a header.

use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The header ids of the `headers` group.
const IDS: [&str; 14] = [
    "reply", "from", "fold", "dot", "close", "up", "to", "msg", "re", "of", "batch", "left",
    "refs", "level",
];

fn entries() -> &'static HashMap<&'static str, String> {
    static E: OnceLock<HashMap<&'static str, String>> = OnceLock::new();
    E.get_or_init(|| {
        let g: Value = serde_json::from_str(super::grammar::SHIPPED_GRAMMAR)
            .expect("the shipped grammar is JSON");
        IDS.iter()
            .map(|id| match g["headers"][*id].as_str() {
                Some(t) if !t.is_empty() => (*id, t.to_string()),
                _ => panic!("the shipped grammar has no headers.{id}"),
            })
            .collect()
    })
}

/// One entry of the `headers` group.
///
/// # Panics
/// `id` is not one of the group's ids.
#[must_use]
pub fn header(id: &str) -> &'static str {
    entries()
        .get(id)
        .unwrap_or_else(|| panic!("no header {id}"))
}

/// A reply block's tag, read: `[reply to <pid> · <target> <verb> · "<title>" · ↑<up> · k of m in batch <b> · N still running]`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reply {
    /// The call's id as written (`-` when nothing dispatched).
    pub pid: String,
    /// The agent the call went to.
    pub target: String,
    /// The verb it ran.
    pub verb: String,
    /// The call's title.
    pub title: Option<String>,
    /// The `↑` link, as written.
    pub up: Option<String>,
    /// `(k, m, batch token)`.
    pub batch: Option<(u64, u64, String)>,
    /// Byte offset just past the tag.
    pub end: usize,
}

/// A peer message's line, read: `[from <sender> · to a, b · msg N · re N]`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Vouched {
    /// The sender.
    pub from: String,
    /// The message id.
    pub msg: Option<u64>,
    /// The message it answers.
    pub re: Option<u64>,
    /// Byte offset just past the line.
    pub end: usize,
}

fn readers() -> &'static (Regex, Regex) {
    static R: OnceLock<(Regex, Regex)> = OnceLock::new();
    R.get_or_init(|| {
        let h = |id: &str| regex::escape(header(id));
        let (dot, close) = (h("dot"), h("close"));
        let from = format!(
            r"^{from}(?P<from>[^\s{dot}{close}]+)(?: {dot} {to}[^{dot}{close}]+)?(?: {dot} {msg}(?P<msg>\d+))?(?: {dot} {re}(?P<re>\d+))?[^{close}]*{close}",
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
        (Regex::new(&from).expect("the from pattern"), Regex::new(&reply).expect("the reply pattern"))
    })
}

/// The `[reply to …]` tag opening `content`.
#[must_use]
pub fn reply(content: &str) -> Option<Reply> {
    let c = readers().1.captures(content)?;
    let text = |n: &str| c.name(n).map(|m| m.as_str().to_string());
    Some(Reply {
        pid: text("pid")?,
        target: text("target")?,
        verb: text("verb")?,
        title: text("title"),
        up: text("up"),
        batch: match (c.name("n"), c.name("m"), c.name("b")) {
            (Some(n), Some(m), Some(b)) => Some((
                n.as_str().parse().ok()?,
                m.as_str().parse().ok()?,
                b.as_str().to_string(),
            )),
            _ => None,
        },
        end: c.get(0)?.end(),
    })
}

/// Every reply tag in `text`, wherever it stands (a scripted model reads a request's
/// whole text, not one message's head); each `end` is an offset into `text`.
#[must_use]
pub fn replies_in(text: &str) -> Vec<Reply> {
    let open = header("reply");
    text.match_indices(open)
        .filter_map(|(at, _)| {
            reply(&text[at..]).map(|r| Reply {
                end: at + r.end,
                ..r
            })
        })
        .collect()
}

/// The `[from …]` line opening `content`.
#[must_use]
pub fn from(content: &str) -> Option<Vouched> {
    let c = readers().0.captures(content)?;
    Some(Vouched {
        from: c.name("from")?.as_str().to_string(),
        msg: c.name("msg").and_then(|m| m.as_str().parse().ok()),
        re: c.name("re").and_then(|m| m.as_str().parse().ok()),
        end: c.get(0)?.end(),
    })
}

/// Whether `content` opens with a reply tag.
#[must_use]
pub fn is_reply(content: &str) -> bool {
    reply(content).is_some()
}

/// Whether `content` opens with a reply header's opener (a tag whose body may be cut).
#[must_use]
pub fn opens_reply(content: &str) -> bool {
    content.starts_with(header("reply"))
}

/// Whether `content` opens with a fold's mark.
#[must_use]
pub fn opens_fold(content: &str) -> bool {
    content.starts_with(header("fold"))
}

/// Whether `content` opens with a peer message's line.
#[must_use]
pub fn opens_from(content: &str) -> bool {
    content.starts_with(header("from"))
}

/// One message into its reply blocks (a blank line FOLLOWED BY a tag splits). A message
/// with no tag is one block.
#[must_use]
pub fn reply_blocks(content: &str) -> Vec<&str> {
    let mark = format!("\n\n{}", header("reply"));
    let (mut out, mut start, mut search) = (Vec::new(), 0usize, 0usize);
    while let Some(rel) = content[search..].find(&mark) {
        let at = search + rel;
        let cut = at + 2;
        if is_reply(&content[cut..]) {
            out.push(&content[start..at]);
            start = cut;
        }
        search = cut;
    }
    out.push(&content[start..]);
    out
}

/// A reply tag, written.
#[must_use]
pub fn reply_head(
    pid: &str,
    target_verb: (&str, &str),
    title: Option<&str>,
    up: Option<&str>,
) -> String {
    let dot = header("dot");
    let mut tag = format!(
        "{}{pid} {dot} {} {}",
        header("reply"),
        target_verb.0,
        target_verb.1
    );
    if let Some(t) = title {
        tag.push_str(&format!(" {dot} \"{t}\""));
    }
    if let Some(u) = up {
        tag.push_str(&format!(" {dot} {}{u}", header("up")));
    }
    tag.push_str(header("close"));
    tag
}

/// The same tag with its pid replaced.
#[must_use]
pub fn with_pid(content: &str, pid: &str) -> Option<String> {
    let r = reply(content)?;
    let old = format!("{}{} ", header("reply"), r.pid);
    Some(format!(
        "{}{pid} {}",
        header("reply"),
        &content[old.len()..]
    ))
}

/// A peer message's line, written: `[from <sender> · msg <n>]` (the `msg` segment only
/// when given).
#[must_use]
pub fn from_head(sender: &str, msg: Option<u64>) -> String {
    let dot = header("dot");
    match msg {
        Some(m) => format!(
            "{}{sender} {dot} {}{m}{}",
            header("from"),
            header("msg"),
            header("close")
        ),
        None => format!("{}{sender}{}", header("from"), header("close")),
    }
}

/// A fold's mark without its title: `[fold <id> · <refs> refs · L<level>]`.
#[must_use]
pub fn fold_mark(id: i64, refs: usize, level: i64) -> String {
    let dot = header("dot");
    format!(
        "{}{id} {dot} {refs} {} {dot} {}{level}{}",
        header("fold"),
        header("refs"),
        header("level"),
        header("close")
    )
}

/// A fold's mark, written: `[fold <id> · <refs> refs · L<level>] "<title>"`.
#[must_use]
pub fn fold_head(id: i64, refs: usize, level: i64, title: &str) -> String {
    format!("{} \"{title}\"", fold_mark(id, refs, level))
}

/// The fold mark's opening up to and including the id and its space: `[fold <id> `.
#[must_use]
pub fn fold_open_of(id: i64) -> String {
    format!("{}{id} ", header("fold"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let head = reply_head("4711", ("notes", "read"), Some("t"), Some("4660"));
        assert_eq!(
            head,
            "[reply to 4711 \u{b7} notes read \u{b7} \"t\" \u{b7} \u{2191}4660]"
        );
        let r = reply(&head).expect("a tag");
        assert_eq!(
            (
                r.pid.as_str(),
                r.target.as_str(),
                r.verb.as_str(),
                r.title.as_deref(),
                r.up.as_deref(),
                r.end
            ),
            ("4711", "notes", "read", Some("t"), Some("4660"), head.len())
        );
        let f = from_head("w1", Some(9));
        assert_eq!(f, "[from w1 \u{b7} msg 9]");
        let v = from(&f).expect("a line");
        assert_eq!(
            (v.from.as_str(), v.msg, v.re, v.end),
            ("w1", Some(9), None, f.len())
        );
        assert_eq!(
            fold_head(8132, 8, 1, "t"),
            "[fold 8132 \u{b7} 8 refs \u{b7} L1] \"t\""
        );
        assert_eq!(fold_open_of(8132), "[fold 8132 ");
        assert_eq!(fold_mark(8132, 8, 1), "[fold 8132 \u{b7} 8 refs \u{b7} L1]");
    }

    #[test]
    fn a_tag_reads_its_batch_place_and_a_quoted_one_is_no_tag() {
        let r =
            reply("[reply to 3 \u{b7} x reflect \u{b7} 2 of 5 in batch b9]\nbody").expect("a tag");
        assert_eq!(r.batch, Some((2, 5, "b9".to_string())));
        // with the calls that still run counted after it (#1308)
        let head = "[reply to 3 \u{b7} x reflect \u{b7} 2 of 5 in batch b9 \u{b7} 3 still running]";
        let r = reply(&format!("{head}\nbody")).expect("a tag");
        assert_eq!(
            (r.batch, r.end),
            (Some((2, 5, "b9".to_string())), head.len())
        );
        assert!(reply("prose [reply to 3 \u{b7} x reflect]").is_none());
        assert!(reply("[reply to 3 x reflect]").is_none());
        assert!(from("quoted [from a \u{b7} msg 1]").is_none());
    }

    #[test]
    fn replies_in_finds_every_tag_and_blocks_split_on_them() {
        let text = "[reply to 1 \u{b7} a r \u{b7} 1 of 2 in batch b]\none\n\n[reply to 2 \u{b7} a r \u{b7} 2 of 2 in batch b]\ntwo\n\nsame block";
        assert_eq!(replies_in(text).len(), 2);
        let mid = "lead in\n[reply to 7 \u{b7} ex run] tail";
        assert_eq!(&mid[replies_in(mid)[0].end..], " tail");
        let b = reply_blocks(text);
        assert_eq!(b.len(), 2);
        assert!(b[1].starts_with("[reply to 2") && b[1].ends_with("same block"));
        assert_eq!(reply_blocks("just prose").len(), 1);
    }

    #[test]
    fn with_pid_replaces_only_the_pid() {
        assert_eq!(
            with_pid("[reply to 7 \u{b7} n read]\nbody", "9").as_deref(),
            Some("[reply to 9 \u{b7} n read]\nbody")
        );
        assert_eq!(with_pid("no tag", "9"), None);
    }
}
