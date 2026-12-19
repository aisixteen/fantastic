//! The markup of the native dialects: the model families' own call blocks and the thought
//! tags their bundled templates write. None of it is the call grammar
//! ([`crate::grammar::Grammar`]): these are the strings each family's chat template and
//! parser use, whatever set is loaded.

use crate::grammar::Grammar;

/// The thought tags of the bundled templates: (opener, closer).
pub(super) const THOUGHT_TAGS: [(&str, &str); 2] =
    [("<think>", "</think>"), ("<mm:think>", "</mm:think>")];

/// The native dialects' call blocks (opener, closer).
const NATIVE: [(&str, &str); 8] = [
    ("<tool_call>", "</tool_call>"),
    ("<minimax:tool_call>", "</minimax:tool_call>"),
    ("]<]minimax[>[<tool_call>", "]<]minimax[>[</tool_call>"),
    ("<|tool_call>", "<tool_call|>"),
    ("<｜tool▁calls▁begin｜>", "<｜tool▁calls▁end｜>"),
    ("<|tool_calls_section_begin|>", "<|tool_calls_section_end|>"),
    ("<|content_invoke_tool_json|>", "<|end_message|>"),
    ("<|content_invoke_tool_text|>", "<|end_message|>"),
];

/// Every call block a model may write other than our JSON form (opener, closer): our XML
/// twin's, in the grammar `g`, then the native dialects'. A think closer inside one is a
/// value's text, never a thought's end ([`crate::think::stray_end`]).
pub(crate) fn native_blocks(g: &Grammar) -> Vec<(&str, &str)> {
    std::iter::once((g.call_open(), g.call_close()))
        .chain(NATIVE)
        .collect()
}

/// The openers of every marker the active form reads as a wrapper: its call blocks, its
/// reasoning span and the bundled thought tags. A `<name>` that is none of these is prose
/// (`<div>`), never a wrapper around a call.
pub(crate) fn wrapper_openers(g: &Grammar) -> Vec<&str> {
    native_blocks(g)
        .into_iter()
        .map(|(open, _)| open)
        .chain(std::iter::once(g.think_open()))
        .chain(THOUGHT_TAGS.iter().map(|(open, _)| *open))
        .collect()
}
