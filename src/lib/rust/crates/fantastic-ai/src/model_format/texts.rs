//! THE TEXTS A MODEL IS SHOWN that the harness writes (#766, #760, #854): the system
//! sections, the markers, the re-ask and the checker's words, every one a resource file
//! (`res/texts/`, `res/shared/`). One set for every model: a text that shows a call shows
//! OUR form (`{json}`), and the dialect layer ([`crate::dialect`]) writes it
//! as the model's own call text when the map ([`super::map`]) renders it.
//!
//! The faults of a call that is not one (`FAULT_*`) are worded in JSON terms:
//! they are what [`crate::tool_parse::from_call`] refuses a call with.

use super::{Markers, Section};

// ── resources (res/texts, #760) ────────────────────────────────────────────

/// How to reach another agent: the envelope the router dispatches
/// ([`crate::route::route_reply`]), in the system block's how-to.
///
/// It lands in the default system block only because routing exists: a prompt that
/// teaches an envelope nothing dispatches is strictly worse than no prompt at all, so
/// this text and the router are one change. It states facts and a few short working
/// rules: how to address an agent, what `reflect` returns, where `reply_to` sends the
/// answer, how to recognise a reply, and when work counts as done. It never names a
/// loop; an answer ends with `done` or `stop`.
pub(crate) const HOWTO_SEND: &str = include_str!("res/texts/howto_send.txt");
/// The working rules, placed LAST in the default system block: the model follows the
/// most recent instructions most closely, and these must survive a long task brief.
pub(crate) const HOWTO_WORKING: &str = include_str!("res/texts/howto_working.txt");
/// What `reflect` is: `{detail}`, its declaration's detailed text.
pub(crate) const HOWTO_REFLECT: &str = include_str!("res/texts/howto_reflect.txt");
/// The context window: compaction, the markers and the `recall` that reads them again.
pub(crate) const HOWTO_CONTEXT: &str = include_str!("res/texts/howto_context.txt");
/// Titling calls, when the record sets `context_titles`: a title is what remains once
/// a body is stripped.
pub(crate) const HOWTO_TITLES: &str = include_str!("res/texts/howto_titles.txt");
/// Replies as rows, when the record sets `context_async` (`_ASYNC_HOWTO`).
pub(crate) const HOWTO_ASYNC: &str = include_str!("res/texts/howto_async.txt");
/// The digest of a reply held in RAM instead of inlined: `{size}`, `{cap_mb}`, `{origin}`, `{pid}`.
pub(crate) const BODY_HELD: &str = include_str!("res/texts/body_held.txt");
/// What stands for a reply too large to inline and to hold: `{size}`, `{cap_mb}`, `{origin}`.
pub(crate) const BODY_NOT_HELD: &str = include_str!("res/texts/body_not_held.txt");
/// What a grep answers for a held body dropped past the cap: `{pid}`, `{cap_mb}`.
pub(crate) const BODY_GONE: &str = include_str!("res/texts/body_gone.txt");
/// The markers, in the reply notation: each names its row's id and the `recall` call.
pub(crate) const MARKERS: Markers = Markers {
    folded_reply: include_str!("res/texts/marker_folded_reply.txt"),
    folded_reply_kept: include_str!("res/texts/marker_folded_reply_kept.txt"),
    folded_recall: include_str!("res/texts/marker_folded_recall.txt"),
    folded_recall_kept: include_str!("res/texts/marker_folded_recall_kept.txt"),
    thought: include_str!("res/texts/marker_thought.txt"),
    stub: include_str!("res/texts/marker_stub.txt"),
    image_anchor: include_str!("res/texts/marker_image_anchor.txt"),
    image_alt: include_str!("res/texts/marker_image_alt.txt"),
    notice_head: super::NOTICE_HEAD,
    notice_summary: super::NOTICE_SUMMARY,
    notice_omitted: super::NOTICE_OMITTED,
    notice_stripped: super::NOTICE_STRIPPED,
    notice_tail: include_str!("res/texts/notice_tail.txt"),
};
/// Where a call's body goes, in the tag form: shown on a refusal for a missing body
/// (#818). Another type swaps it by exact match for its own form.
pub(crate) const BODY: &str = include_str!("res/texts/report_body.txt");
/// A checker report's first line: `{line}`, `{col}`.
pub(crate) const REPORT_HEAD: &str = include_str!("res/texts/report_head.txt");
/// [`REPORT_HEAD`] when the answer's other calls ran: `{line}`, `{col}`.
pub(crate) const REPORT_HEAD_RAN: &str = include_str!("res/texts/report_head_ran.txt");
/// Why a call inside a wrapper tag is refused.
pub(crate) const REPORT_WRAPPED: &str = include_str!("res/texts/report_wrapped.txt");
/// Why an answer that holds a wrapper tag and no call is refused: `{tag}`.
pub(crate) const REPORT_WRAPPER_ONLY: &str = include_str!("res/texts/report_wrapper_only.txt");
/// A JSON call object written outside a call.
pub(crate) const REPORT_JSON: &str = include_str!("res/texts/report_json.txt");
/// A call of ours written by a model of another call form.
pub(crate) const REPORT_OTHER_FORM: &str = include_str!("res/texts/report_other_form.txt");
/// The reason of the `stop` the harness writes after the last malformed attempt: `{n}`,
/// the number of attempts (1.8). It holds no text of any attempt.
pub(crate) const STOP_REASON: &str = include_str!("res/texts/stop_reason.txt");
/// The report that re-asks an answer with no call (#795): nothing ran, write the call in
/// the answer, or end with `done`.
pub(crate) const REPORT_NO_CALL: &str = include_str!("res/texts/report_no_call.txt");

// ── the faults of a call that parsed as JSON but is not one of ours ──────────

/// The arguments are JSON, but not an object.
pub(crate) const FAULT_ARGS_SHAPE: &str = include_str!("res/texts/fault_args_shape.txt");
/// A tool name that is not one of ours: `{name}`, `{tools}`.
pub(crate) const FAULT_NOT_A_TOOL: &str = include_str!("res/texts/fault_not_a_tool.txt");
/// A key beside `routing` and `payload` in a send: `{key}`.
pub(crate) const FAULT_SEND_ARGS: &str = include_str!("res/texts/fault_send_args.txt");
/// A send with no `routing` object.
pub(crate) const FAULT_ROUTING: &str = include_str!("res/texts/fault_routing.txt");
/// A key that is not a routing field: `{key}`, `{fields}`.
pub(crate) const FAULT_ROUTING_KEY: &str = include_str!("res/texts/fault_routing_key.txt");
/// A `payload` that is not an object.
pub(crate) const FAULT_PAYLOAD: &str = include_str!("res/texts/fault_payload.txt");
/// A send that names no target.
pub(crate) const FAULT_NO_TARGET: &str = include_str!("res/texts/fault_no_target.txt");
/// A `stop` with no non-empty `reason` (S25).
pub(crate) const FAULT_STOP_REASON: &str = include_str!("res/texts/fault_stop_reason.txt");

/// How a value is written in a call of `d`: the forms that hold values alike share a text;
/// the example is `d`'s own.
pub(crate) fn values(d: &crate::dialect::Dialect) -> String {
    use crate::dialect::Holds;
    let text = match d.holds {
        Holds::Json | Holds::Texts => return include_str!("res/texts/values_json.txt").to_string(),
        Holds::Notation => include_str!("res/texts/values_notation.txt"),
        Holds::Elements => include_str!("res/texts/values_elements.txt"),
    };
    let example = d.value(&serde_json::json!({
        "LIST": ["ONE", "TWO"], "OBJECT": {"KEY": "VALUE"}, "NULL": null
    }));
    // our own form alone frames a text with new lines, and marks a tag at its `<`
    let framed = if d.id == crate::dialect::XML_ID {
        include_str!("res/texts/values_framed.txt")
    } else {
        ""
    };
    super::fill(text, &[("example", &example), ("framed", framed)])
}

/// A section's text.
pub(crate) fn texts(s: Section) -> &'static str {
    match s {
        Section::Send => HOWTO_SEND,
        Section::Reflect => HOWTO_REFLECT,
        Section::Context => HOWTO_CONTEXT,
        Section::Titles => HOWTO_TITLES,
        Section::Async => {
            static ASYNC: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            ASYNC.get_or_init(|| {
                HOWTO_ASYNC.replace(
                    "{cap_mb}",
                    &(crate::memory::HELD_BODIES_CAP / (1024 * 1024)).to_string(),
                )
            })
        }
        Section::Working => HOWTO_WORKING,
        Section::StopReason => STOP_REASON,
        Section::NoCall => REPORT_NO_CALL,
        shared => super::shared_text(shared).expect("a shared section"),
    }
}

/// A value as one quoted attribute of the reply notation: `"…"`, with `&`, `<`, `>` and
/// `"` written as entities.
pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The ask a large reply's summary goes with (#868, #960): it bounds the summary to
/// `{budget}` tokens ([`crate::constants::KEEP_SUMMARY_MAX`]); the request itself has no
/// output cap, so a model that thinks first still has room to answer.
pub(crate) const KEEP_SUMMARY_ASK: &str = include_str!("res/texts/keep_summary_ask.txt");

/// `history` given both cursors: it pages one way at a time.
pub(crate) const HISTORY_ONE_WAY: &str = include_str!("res/texts/history_one_way.txt");
/// What a recall of an image row says of its images, in the reply row that carries them: `{n}`.
pub(crate) const RECALL_IMAGES_HERE: &str = include_str!("res/texts/recall_images_here.txt");
/// The same, for a model that is not shown images: `{n}`.
pub(crate) const RECALL_IMAGES_HIDDEN: &str = include_str!("res/texts/recall_images_hidden.txt");
/// What the reply of a recall of an image row says when the store refused the read of the
/// row's images: `{id}`, `{error}`.
pub(crate) const RECALL_IMAGES_FAILED: &str = include_str!("res/texts/recall_images_failed.txt");
/// Why a pass was cut, in the cut marker's head (`[model stopped generating]`).
pub(crate) const CUT_WHY: &str = include_str!("res/texts/cut_why.txt");
/// Why a pass was cut by a `send` with `force`, in the cut marker's head (`[cut off by a new message]`).
pub(crate) const FORCE_WHY: &str = include_str!("res/texts/force_why.txt");
/// The notice after a repeat cut (#1192): `{text}` the repeated stretch, `{seen}` how often.
pub(crate) const REPEAT_NOTICE: &str = include_str!("res/texts/repeat_notice.txt");
/// The error of a pass whose answers looped `{loops}` times in a row (#1192).
pub(crate) const REPEAT_FAILED: &str = include_str!("res/texts/repeat_failed.txt");
/// The title of the fold that stands for a reply cut by a `send` with `force`.
pub(crate) const FORCE_FOLD_TITLE: &str = include_str!("res/texts/force_fold_title.txt");
/// The body of that fold, and the call that reads the reply whole: `{self}`, `{id}`.
pub(crate) const FORCE_FOLD_BODY: &str = include_str!("res/texts/force_fold_body.txt");
/// The line that names a call as not sent: `{name}`, `{to}`.
pub(crate) const CUT_UNSENT: &str = include_str!("res/texts/cut_unsent.txt");
/// Where a not-sent call went when its target was not written.
pub(crate) const CUT_CALLER: &str = include_str!("res/texts/cut_caller.txt");
/// The fault of a native answer with call blocks no call could be read from: `{read}`, `{blocks}`.
pub(crate) const FAULT_BLOCKS: &str = include_str!("res/texts/fault_blocks.txt");
/// A call whose JSON gives `arguments` but no tool name.
pub(crate) const FAULT_NO_TOOL: &str = include_str!("res/texts/fault_no_tool.txt");
/// The head of a call that does not parse as JSON (the parser's error follows).
pub(crate) const FAULT_NOT_JSON: &str = include_str!("res/texts/fault_not_json.txt");
/// A call cut off inside its JSON.
pub(crate) const FAULT_CUT: &str = include_str!("res/texts/fault_cut.txt");
/// The head of native call arguments that do not parse as JSON (the parser's error follows).
pub(crate) const FAULT_ARGS_NOT_JSON: &str = include_str!("res/texts/fault_args_not_json.txt");
/// A value with no closer: `{path}`, `{close}`.
pub(crate) const FAULT_NOT_CLOSED: &str = include_str!("res/texts/fault_not_closed.txt");
/// Text between two values: `{path}`, `{text}`.
pub(crate) const FAULT_TEXT_BETWEEN: &str = include_str!("res/texts/fault_text_between.txt");
/// A name given twice in one object: `{path}`.
pub(crate) const FAULT_TWICE: &str = include_str!("res/texts/fault_twice.txt");
/// Named values and items side by side: `{path}`.
pub(crate) const FAULT_MIXED_VALUES: &str = include_str!("res/texts/fault_mixed_values.txt");
/// An opener that cannot be read: `{tag}`.
pub(crate) const FAULT_TAG: &str = include_str!("res/texts/fault_tag.txt");
/// A closer with nothing open: `{tag}`.
pub(crate) const FAULT_STRAY_CLOSER: &str = include_str!("res/texts/fault_stray_closer.txt");
/// A call whose opener is not there: `{tag}`.
pub(crate) const FAULT_NO_OPENER: &str = include_str!("res/texts/fault_no_opener.txt");
/// A call's opener written wrong: what was written, and the opener.
pub(crate) const FAULT_OPENER_WRONG: &str = include_str!("res/texts/fault_opener_wrong.txt");
/// An object written as JSON text: `{path}`.
pub(crate) const FAULT_JSON_VALUE: &str = include_str!("res/texts/fault_json_value.txt");
/// The line before an error reply whose `reason` is the caller's own mistake: `{reason}`.
pub(crate) const REPLY_FAULT_CALLER: &str = include_str!("res/texts/reply_fault_caller.txt");
/// The line before an error reply whose `reason` says the call did not get through: `{reason}`.
pub(crate) const REPLY_FAULT_SYSTEM: &str = include_str!("res/texts/reply_fault_system.txt");
/// A context that mixes call forms: `{detail}` (owner, 2026-12-03: never a mix).
pub(crate) const FAULT_MIXED_FORMS: &str = include_str!("res/texts/fault_mixed_forms.txt");
/// A pass that failed because its history could not be written in the model's call form: `{detail}`.
pub(crate) const FAULT_RENDER_REFUSED: &str = include_str!("res/texts/fault_render_refused.txt");
/// A pass whose model id is unknown: nothing is sent ([`super::map::PassFault::NoModel`]).
pub(crate) const FAULT_NO_MODEL: &str = include_str!("res/texts/fault_no_model.txt");
/// What the asker of an inquiry is told when the pass that read it fails or gives up:
/// `{agent}`, `{reason}`.
pub(crate) const PASS_FAILED: &str = include_str!("res/texts/pass_failed.txt");
/// The head an inquiry carries on itself: `{asker}`, `{pid}`. It names the answer call
/// without writing it: the call form a model sees is its own, in its instructions.
pub(crate) const INQUIRY_HEAD: &str = include_str!("res/texts/inquiry_head.txt");
/// A call with no `arguments` (owner, 2026-12-03: no default of `{}`).
pub(crate) const FAULT_NO_ARGUMENTS: &str = include_str!("res/texts/fault_no_arguments.txt");
/// A message whose role has no rendering rule: `{role}`.
pub(crate) const FAULT_UNKNOWN_ROLE: &str = include_str!("res/texts/fault_unknown_role.txt");
/// A stored message whose pieces do not parse: `{detail}`.
pub(crate) const FAULT_CORRUPT_ROW: &str = include_str!("res/texts/fault_corrupt_row.txt");
/// A call grammar entry that must be one char and is not: `{e}`.
pub(crate) const GRAMMAR_NOT_ONE_CHAR: &str = include_str!("res/texts/grammar_not_one_char.txt");
/// The extra a restart notice's `[from …]` head carries for a cut message: `{id}`.
pub(crate) const RESTART_DEAD_LETTER: &str = include_str!("res/texts/restart_dead_letter.txt");
/// A restart notice's line for a call this agent made whose outcome is unknown (it
/// may have run; its result was not stored):
/// `{head}` (its `[reply to …]` head), `{id}`.
pub(crate) const RESTART_NO_REPLY: &str = include_str!("res/texts/restart_no_reply.txt");
/// A restart notice's line for a message to this agent whose outcome was not stored
/// (it may have been answered): `{head}` (its
/// `[from …]` head).
pub(crate) const RESTART_CUT_TO_YOU: &str = include_str!("res/texts/restart_cut_to_you.txt");
/// A restart notice for an agent that had no call cut but messages it had not read at the
/// stop: `{n}` of them.
pub(crate) const RESTART_UNREAD: &str = include_str!("res/texts/restart_unread.txt");
/// A restart notice for an agent whose last answer made calls the store holds no trace of:
/// `{n}` of them.
pub(crate) const RESTART_NO_RECORD: &str = include_str!("res/texts/restart_no_record.txt");
