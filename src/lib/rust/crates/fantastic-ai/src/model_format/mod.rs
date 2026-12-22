//! THE MODEL-FACING TEXT OF A PASS (#766, #854), chat-side.
//!
//! The provider stays a pure raw-text streamer ([`crate::provider`]). The chat owns the
//! DIALECT of a pass ([`crate::dialect`]: chosen from the model id by the declarations
//! there), and one set of texts ([`texts`], `res/texts/`, `res/shared/`). The map
//! ([`map`]) writes every model-visible text from them, and nothing else does: a stored
//! text, a marker or a section that shows a call is written with the dialect's `render`,
//! so each model reads its OWN call form. The model's answer is read once, whole
//! ([`read`]), with the dialect's `parse`.
//!
//! The internal form is OUR call, pure JSON ([`crate::dialect::Call`]; stored as
//! `{json}`): stored rows, the router and every reader of stored call text
//! keep it ([`crate::tool_parse`]).

pub(crate) mod cache;
pub(crate) mod end;
pub(crate) mod hint;
pub(crate) mod map;
pub(crate) mod model_id;
pub(crate) mod pass;
pub(crate) mod read;
pub(crate) mod stored;
pub(crate) mod texts;
pub(crate) mod trace;

#[cfg(test)]
mod tests_cache;
#[cfg(test)]
mod tests_chain;
#[cfg(test)]
mod tests_default;
#[cfg(test)]
mod tests_determinism;
#[cfg(test)]
mod tests_end;
#[cfg(test)]
mod tests_hint;
#[cfg(test)]
mod tests_map;
#[cfg(test)]
mod tests_model_id;
#[cfg(test)]
mod tests_restart;
#[cfg(test)]
mod tests_scale;
#[cfg(test)]
mod tests_stored;
#[cfg(test)]
mod tests_switch;
#[cfg(test)]
mod tests_texts;
#[cfg(test)]
mod tests_trace;

/// The id of the dialect of a model no declaration names: our own form.
pub(crate) const DEFAULT: &str = crate::dialect::DEFAULT_ID;

/// The dialect the chat `me` reads and writes, by its record and the model last named to it.
pub(crate) fn dialect_of(
    me: &fantastic_kernel::AgentId,
    kernel: &fantastic_kernel::Kernel,
) -> &'static crate::dialect::Dialect {
    let meta = crate::helpers::agent_meta(me, kernel);
    let model = model_id::model_of(&meta, &crate::state::state_for(kernel, me), || None);
    crate::dialect::for_model(
        model.as_deref().unwrap_or_default(),
        crate::remote_provider::call_form_of(&meta).as_deref(),
    )
}

/// A section of the system block, or a text the harness writes: what
/// [`texts::texts`] answers for. A section with no call form in it is one shared text
/// (`res/shared/`); one that shows a call form is one text too (`res/texts/`, in OUR
/// form), written per model by the dialect when the map renders it.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Section {
    /// The date the thread began and where the time now comes from (`{date}`, `{offset}`).
    Env,
    /// How to reach another agent.
    Send,
    /// What `reflect` is (`{detail}`, its declaration).
    Reflect,
    /// The context window: compaction, markers, `recall`.
    Context,
    /// The memory store (`{store}`).
    Memory,
    /// Titling calls (`context_titles`).
    Titles,
    /// Replies as rows (`context_async`).
    Async,
    /// The `line_summary` call (`line_summaries`).
    LineSummary,
    /// The working rules, last.
    Working,
    /// The reason of the harness's `stop` (`{n}` attempts); not a system section.
    StopReason,
    /// The report that re-asks an answer with no call; not a system section.
    NoCall,
}

impl Section {
    /// Every section, in the order of the enum.
    pub(crate) const ALL: [Self; 11] = [
        Self::Env,
        Self::Send,
        Self::Reflect,
        Self::Context,
        Self::Memory,
        Self::Titles,
        Self::Async,
        Self::LineSummary,
        Self::Working,
        Self::StopReason,
        Self::NoCall,
    ];
}

/// The marker templates (`res/texts/marker_*.txt`): one per kind of piece that
/// stands for something the view does not show whole ([`map::Piece`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Markers {
    /// An answered large reply block, folded.
    pub(crate) folded_reply: &'static str,
    /// The same, with the summary the model kept of it.
    pub(crate) folded_reply_kept: &'static str,
    /// An answered reply to the model's own `recall`, folded.
    pub(crate) folded_recall: &'static str,
    /// The same, with the summary the model kept of it.
    pub(crate) folded_recall_kept: &'static str,
    /// The thinking of an earlier answer, on the next user-side message.
    pub(crate) thought: &'static str,
    /// A reply block whose body a strategy stripped.
    pub(crate) stub: &'static str,
    /// An image the model has answered, left out of the request.
    pub(crate) image_anchor: &'static str,
    /// An image the model cannot be shown.
    pub(crate) image_alt: &'static str,
    /// The `keep` call template after a reply block that will fold.
    /// The context notice's first line (`{strategy}`, `{dropped}`).
    pub(crate) notice_head: &'static str,
    /// Its summary of the dropped span (`{summary}`).
    pub(crate) notice_summary: &'static str,
    /// Its line on a span omitted in place.
    pub(crate) notice_omitted: &'static str,
    /// Its line on stripped bodies (`{stripped}`, `{bytes}`).
    pub(crate) notice_stripped: &'static str,
    /// Its last line: how to page messages back.
    pub(crate) notice_tail: &'static str,
}

impl Markers {
    /// Every template, with its kind's name.
    pub(crate) fn all(&self) -> [(&'static str, &'static str); 13] {
        [
            ("folded_reply", self.folded_reply),
            ("folded_reply_kept", self.folded_reply_kept),
            ("folded_recall", self.folded_recall),
            ("folded_recall_kept", self.folded_recall_kept),
            ("thought", self.thought),
            ("stub", self.stub),
            ("image_anchor", self.image_anchor),
            ("image_alt", self.image_alt),
            ("notice_head", self.notice_head),
            ("notice_summary", self.notice_summary),
            ("notice_omitted", self.notice_omitted),
            ("notice_stripped", self.notice_stripped),
            ("notice_tail", self.notice_tail),
        ]
    }
}

/// ONE DIALECT, AS THE MAP USES IT: how a model's calls are written and read. [`map`]
/// writes every model-visible text from it, and nothing else does.
#[derive(Clone, Copy)]
pub(crate) struct Decl {
    /// The dialect ([`crate::dialect::for_model`]).
    pub(crate) dialect: &'static crate::dialect::Dialect,
}

impl Decl {
    /// The dialect's id: a cache key part and a trace value.
    pub(crate) fn name(&self) -> &'static str {
        self.dialect.id
    }
}

/// The environment section: the date the thread began, and where the time now comes from.
pub(crate) const ENV: &str = include_str!("res/shared/env.txt");
/// The memory store section (`{store}`).
pub(crate) const MEMORY: &str = include_str!("res/shared/howto_memory.txt");
/// The one line on the `line_summary` call.
pub(crate) const LINE_SUMMARY: &str = include_str!("res/shared/howto_line_summary.txt");

/// The context notice's lines that show no call form.
pub(crate) const NOTICE_HEAD: &str = include_str!("res/shared/notice_head.txt");
/// See [`NOTICE_HEAD`].
pub(crate) const NOTICE_SUMMARY: &str = include_str!("res/shared/notice_summary.txt");
/// See [`NOTICE_HEAD`].
pub(crate) const NOTICE_OMITTED: &str = include_str!("res/shared/notice_omitted.txt");
/// See [`NOTICE_HEAD`].
pub(crate) const NOTICE_STRIPPED: &str = include_str!("res/shared/notice_stripped.txt");
/// The re-ask after the harness cut a pass's thinking at its cap (`{budget}`, #782).
pub(crate) const NOTICE_THINKING_CUT: &str = include_str!("res/shared/notice_thinking_cut.txt");
/// The note that re-asks an answer that repeated a call (#947): `{name}`, `{count}`.
pub(crate) const NOTICE_REPEAT: &str = include_str!("res/shared/notice_repeat.txt");
/// The harness's `stop` reason after a second thinking cut in one pass (`{budget}`, #782).
pub(crate) const STOP_REASON_THINKING: &str = include_str!("res/shared/stop_reason_thinking.txt");

/// A shared section's text, `None` for one that shows a call (its text is in [`texts`]).
pub(crate) fn shared_text(s: Section) -> Option<&'static str> {
    match s {
        Section::Env => Some(ENV),
        Section::Memory => Some(MEMORY),
        Section::LineSummary => Some(LINE_SUMMARY),
        _ => None,
    }
}

/// The declaration of the dialect `id` (a pass's kind), built once per id, in the whole
/// shipped grammar.
pub(crate) fn of(id: &str) -> &'static Decl {
    offering(id, true)
}

/// The declaration of the dialect `id` as a chat reads its model's answers: in the whole
/// grammar, or, for a record that leaves the `line_summary` call off, in the set without it
/// ([`crate::grammar::Grammar::offering`], #709). Built once per id and set.
pub(crate) fn offering(id: &str, line_summary: bool) -> &'static Decl {
    type Decls = std::sync::OnceLock<Vec<(&'static str, Decl)>>;
    static ALL: Decls = std::sync::OnceLock::new();
    static NO_LINE: Decls = std::sync::OnceLock::new();
    let cell = if line_summary { &ALL } else { &NO_LINE };
    cell.get_or_init(|| {
        crate::dialect::ids()
            .into_iter()
            .map(|id| {
                (
                    id,
                    Decl {
                        dialect: crate::dialect::offering(id, line_summary),
                    },
                )
            })
            .collect()
    })
    .iter()
    .find(|(i, _)| *i == id)
    .map(|(_, d)| d)
    .unwrap_or_else(|| panic!("dialect `{id}` is not declared"))
}

/// A resource text with each `{key}` replaced by its value, in one pass: a value is never
/// scanned again, and a `{…}` that names no key stays as written. No other markup.
pub(crate) fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    'scan: while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        for (key, value) in values {
            if let Some(after) = tail.strip_prefix(key).and_then(|a| a.strip_prefix('}')) {
                out.push_str(value);
                rest = after;
                continue 'scan;
            }
        }
        out.push('{');
        rest = tail;
    }
    out.push_str(rest);
    out
}
