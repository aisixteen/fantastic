//! THE STREAM WATCH (#1192): the ONE entry point every check of a streaming answer runs
//! through, and the ONE loop that reads a provider's stream ([`read`]).
//!
//! BLOCKS, NOT TOKENS. Each token is appended and costs one compare; the text checks run
//! only on a BLOCK: the stable text grown by at least [`MIN_BLOCK`] bytes, ending at its
//! last newline, the newest [`HOLD`] bytes never read (a marker may still be forming
//! there). A line that never ends becomes a block at [`LONG_LINE`] bytes. Every byte is
//! read once by each block check.
//!
//! THE CHECKS, in order:
//! - THINKING CAP (#782, #973): per token, as it must see a span open at once; a span
//!   open with no text is bounded by its time ([`Watch::idle_left`]).
//! - END OF THE ANSWER (#947, [`crate::model_format::end`]): per block.
//! - REPEAT ([`crate::repeat_check`]): per block, when the chat's record sets one.
//!
//! A STALL is not here: it counts the wire's bytes (pings and keep-alives carry no
//! token), so it stays in each backend's reader and reaches [`read`] as an error.
//!
//! A check here only DROPS the stream: the chat reads the whole answer at its settle
//! and judges it again, so an answer is cut the same way whether the stream ran on.

use std::time::Duration;

use futures_util::StreamExt;

use crate::model_format::end::{end_of, HOLD};
use crate::model_format::Decl;
use crate::provider::{ProviderError, ProviderEvent, ProviderStream};
use crate::repeat_check::{Check, Config};
use crate::think::ThinkMeter;

/// The least new stable text a block holds.
pub(crate) const MIN_BLOCK: usize = 256;
/// A line with no newline this long is a block all the same.
pub(crate) const LONG_LINE: usize = 4096;

/// Why the stream was dropped before it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    /// The answer ended ([`crate::model_format::end`]).
    End,
    /// The thinking passed its cap: its span is closed.
    Thinking,
    /// The answer repeats itself.
    Repeat,
}

/// The checks of one stream.
pub(crate) struct Watch {
    text: String,
    /// What had come after the end of the answer: the settle tells the model of a call in it.
    after: String,
    /// The text every block check has read.
    stable: usize,
    think: Option<ThinkMeter>,
    decl: &'static Decl,
    /// The stable length the end check last parsed.
    end_read: usize,
    repeat: Option<Check>,
}

impl Watch {
    /// The checks for `model`, the chat's `call_form`, its thinking meter and its repeat check.
    pub(crate) fn new(
        model: &str,
        call_form: Option<&str>,
        think: Option<ThinkMeter>,
        repeat: Option<Config>,
    ) -> Self {
        Self {
            text: String::new(),
            after: String::new(),
            stable: 0,
            think,
            decl: crate::model_format::of(crate::dialect::for_model(model, call_form).id),
            end_read: 0,
            repeat: repeat.map(Check::new),
        }
    }

    /// THE ONE ENTRY: a token. `Some`: the answer ends here, the text already cut (or its
    /// thinking span closed).
    pub(crate) fn token(&mut self, t: &str) -> Option<Why> {
        let over = self
            .think
            .as_mut()
            .is_some_and(|m| m.feed(t) && m.is_open());
        self.text.push_str(t);
        if over {
            return Some(self.close_thinking());
        }
        if self.text.len() - self.stable < MIN_BLOCK + HOLD {
            return None;
        }
        self.block()
    }

    /// The longest silence allowed now: an open thinking span with no text yet.
    pub(crate) fn idle_left(&self) -> Option<Duration> {
        self.think.as_ref().and_then(ThinkMeter::hidden_left)
    }

    /// That silence passed: the thinking is cut.
    pub(crate) fn idle(&mut self) -> Why {
        self.close_thinking()
    }

    /// The text read, as the answer stands.
    #[cfg(test)]
    pub(crate) fn into_text(self) -> String {
        self.text
    }

    fn close_thinking(&mut self) -> Why {
        self.text
            .push_str(crate::grammar::Grammar::shipped().think_close());
        Why::Thinking
    }

    /// The next block, when one is stable: its checks run.
    fn block(&mut self) -> Option<Why> {
        let text = &self.text;
        let mut cap = text.len() - HOLD;
        while !text.is_char_boundary(cap) {
            cap -= 1;
        }
        let to = match text[self.stable..cap].rfind('\n') {
            Some(i) => self.stable + i + 1,
            None if cap - self.stable >= LONG_LINE => cap,
            None => return None,
        };
        let from = self.stable;
        self.stable = to;
        if let Some(why) = self.end_check(from, to) {
            return Some(why);
        }
        let hit = self
            .repeat
            .as_mut()
            .and_then(|c| c.feed(&self.text[from..to]));
        if hit.is_some() {
            self.text.truncate(to);
            return Some(Why::Repeat);
        }
        None
    }

    /// END OF THE ANSWER over the block `from..to`: parsed when a call block opens in it
    /// (read with a margin, a marker may straddle) or the text grew an eighth.
    fn end_check(&mut self, from: usize, to: usize) -> Option<Why> {
        // the end is read up to whole lines only
        let lines = if self.text.as_bytes()[to - 1] == b'\n' {
            to
        } else {
            self.text[..to].rfind('\n').map_or(0, |i| i + 1)
        };
        if lines <= self.end_read {
            return None;
        }
        let mut margin = from.saturating_sub(HOLD);
        while !self.text.is_char_boundary(margin) {
            margin -= 1;
        }
        let opened = self
            .decl
            .dialect
            .read(&self.text[margin..lines.max(margin)])
            .iter()
            .any(crate::dialect::Part::is_call);
        if !opened && lines - self.end_read < (self.end_read / 8).max(MIN_BLOCK) {
            return None;
        }
        self.end_read = lines;
        // read in its own fault scope: what the settle reads again is judged there
        let at = crate::model_format::map::capture(|| end_of(&self.text[..lines], self.decl))
            .0?
            .0;
        let keep = self.text[..at].trim_end().len();
        self.after = self.text.split_off(keep);
        Some(Why::End)
    }
}

/// THE ONE LOOP: `stream` read through `watch`. `each` gets every piece of text as it
/// comes (and the close of a thinking span the cap ended). The text read, with what had come
/// after the answer's end, and why it was dropped early; a wire error (a stall among them)
/// ends it as that error. The error of a pass cut at its output bound takes the text read
/// before it with it ([`ProviderError::cut`]).
pub(crate) async fn read<F, Fut>(
    mut stream: ProviderStream,
    mut watch: Watch,
    mut each: F,
) -> Result<(String, Option<Why>), ProviderError>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let why = loop {
        let next = match watch.idle_left() {
            Some(left) => tokio::time::timeout(left, stream.next()).await.ok(),
            None => Some(stream.next().await),
        };
        let Some(next) = next else {
            let why = watch.idle();
            each(crate::grammar::Grammar::shipped().think_close().to_string()).await;
            break Some(why);
        };
        let Some(ev) = next else { break None };
        let ProviderEvent::Token(t) = match ev {
            Ok(ev) => ev,
            Err(mut e) => {
                if e.text.is_some() {
                    e.text = Some(std::mem::take(&mut watch.text) + &watch.after);
                }
                return Err(e);
            }
        };
        each(t.clone()).await;
        match watch.token(&t) {
            Some(Why::Thinking) => {
                each(crate::grammar::Grammar::shipped().think_close().to_string()).await;
                break Some(Why::Thinking);
            }
            Some(why) => break Some(why),
            None => {}
        }
    };
    drop(stream);
    Ok((watch.text + &watch.after, why))
}

#[cfg(test)]
#[path = "tests_stream_watch.rs"]
mod tests;
