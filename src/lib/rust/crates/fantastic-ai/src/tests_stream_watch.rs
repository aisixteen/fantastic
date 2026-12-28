//! The stream watch (#1192): each check alone, the checks together, the one loop, and
//! its cost.

use super::*;
use crate::grammar::Grammar;
use crate::repeat_check::Config;

const MODEL: &str = "claude-sonnet-5-5";
const STOP: &str = "{\"name\":\"stop\",\"arguments\":{\"reason\":\"why\"}}\n";

fn open() -> &'static str {
    Grammar::shipped().think_open()
}
fn close() -> &'static str {
    Grammar::shipped().think_close()
}

/// Ordinary prose: every line its own words (no stretch of 50 chars comes back).
fn prose(lines: usize) -> String {
    const WORDS: [&str; 16] = [
        "adder", "test", "fails", "because", "muler", "adds", "where", "it", "should", "multiply",
        "commit", "the", "tree", "is", "clean", "now",
    ];
    let mut seed = 0x9e37_79b9_u64;
    let mut word = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        WORDS[(seed % 16) as usize]
    };
    (0..lines)
        .map(|_| (0..12).map(|_| word()).collect::<Vec<_>>().join(" ") + ".\n")
        .collect()
}

/// The loop of the 228k transcript, in short.
fn looping(times: usize) -> String {
    "I'll call.\n\n".repeat(times)
}

fn watch(think: Option<i64>, repeat: bool) -> Watch {
    Watch::new(
        MODEL,
        None,
        think.map(|b| ThinkMeter::new(Grammar::shipped(), b)),
        repeat.then(Config::default),
    )
}

/// `text` fed in pieces of `n` chars: why it ended, and the text it kept.
fn feed(mut w: Watch, text: &str, n: usize) -> (Option<Why>, String) {
    let chars: Vec<char> = text.chars().collect();
    for piece in chars.chunks(n) {
        if let Some(why) = w.token(&piece.iter().collect::<String>()) {
            return (Some(why), w.into_text());
        }
    }
    (None, w.into_text())
}

const SIZES: [usize; 5] = [1, 3, 7, 64, 1000];

// ---- each check alone ----

/// END: the first `stop` ends the answer, cut right after it, whatever the token sizes.
#[test]
fn end_alone_cuts_at_the_stop_for_any_chunking() {
    let before = prose(3);
    let text = format!("{before}{STOP}{}", prose(40));
    for n in SIZES {
        let (why, kept) = feed(watch(None, false), &text, n);
        assert_eq!(why, Some(Why::End), "chunk {n}");
        assert_eq!(kept, format!("{before}{STOP}").trim_end(), "chunk {n}");
    }
}

/// END: an answer with no `stop` runs to its end.
#[test]
fn end_alone_lets_a_clean_answer_run() {
    for n in SIZES {
        assert_eq!(
            feed(watch(None, false), &prose(200), n).0,
            None,
            "chunk {n}"
        );
    }
}

/// THINKING: past the cap the span is closed and the stream ends; under it, nothing.
#[test]
fn thinking_alone_cuts_past_its_cap() {
    let long = format!("{}{}", open(), "pondering the adder again ".repeat(400));
    let (why, kept) = feed(watch(Some(100), false), &long, 7);
    assert_eq!(why, Some(Why::Thinking));
    assert!(kept.ends_with(close()), "the span is closed");
    let short = format!("{}a short thought{}{}", open(), close(), prose(5));
    assert_eq!(feed(watch(Some(100), false), &short, 7).0, None);
}

/// THINKING: a span open with no text has a time bound.
#[tokio::test(start_paused = true)]
async fn thinking_alone_bounds_a_silent_span() {
    let mut w = watch(Some(100), false);
    assert_eq!(w.idle_left(), None, "no span open");
    assert_eq!(w.token(open()), None);
    assert!(w.idle_left().is_some(), "a silent open span is timed");
    assert_eq!(w.idle(), Why::Thinking);
    assert!(w.into_text().ends_with(close()));
}

/// REPEAT: a loop is caught early, whatever the token sizes, and kept to its block's end.
#[test]
fn repeat_alone_catches_a_loop_early_for_any_chunking() {
    let text = format!("{}{}", prose(2), looping(2000));
    for n in SIZES {
        let (why, kept) = feed(watch(None, true), &text, n);
        assert_eq!(why, Some(Why::Repeat), "chunk {n}");
        assert!(kept.len() < 2500, "chunk {n}: cut at {}", kept.len());
        assert!(kept.ends_with('\n'), "chunk {n}: a block ends at a line");
    }
}

/// REPEAT: a line that never ends is read all the same.
#[test]
fn repeat_alone_catches_a_loop_with_no_newline() {
    let (why, kept) = feed(watch(None, true), &"I'll call now. ".repeat(3000), 64);
    assert_eq!(why, Some(Why::Repeat));
    assert!(kept.len() <= 3 * LONG_LINE, "cut at {}", kept.len());
}

/// REPEAT: off, the same loop runs to its end; prose never trips it.
#[test]
fn repeat_off_or_on_prose_cuts_nothing() {
    assert_eq!(feed(watch(None, false), &looping(2000), 7).0, None, "off");
    assert_eq!(feed(watch(None, true), &prose(2000), 7).0, None, "prose");
}

/// REPEAT: a long call on one line, a table in it that names one file in each row, runs to
/// the answer's end, whatever the token sizes.
#[test]
fn repeat_leaves_a_long_call_alone() {
    let table: String = (0..200)
        .map(|n| format!("| Step {n} | {n} files | [docs/the_one_report_of_the_project.pdf] |\n"))
        .collect();
    let write = serde_json::json!({"type": "write", "path": "table.md", "bytes": table});
    let call = crate::dialect::written::send(crate::model_format::DEFAULT, "files", write);
    let text = format!("{}{call}\n{STOP}{}", prose(2), prose(40));
    for n in SIZES {
        let (why, kept) = feed(watch(None, true), &text, n);
        assert_eq!(why, Some(Why::End), "chunk {n}");
        assert!(kept.contains(&call), "chunk {n}");
        assert_eq!(crate::repeat_check::settle(&kept, &Config::default()), None);
    }
}

// ---- the checks together ----

/// A `stop` before the loop: the answer ended there, the loop is never read.
#[test]
fn together_end_comes_before_repeat() {
    let text = format!("{}{STOP}{}", prose(2), looping(2000));
    assert_eq!(feed(watch(Some(100_000), true), &text, 7).0, Some(Why::End));
}

/// A loop inside a thinking span past its cap: the cap ends it first (per token).
#[test]
fn together_thinking_comes_before_repeat() {
    let text = format!("{}{}", open(), looping(2000));
    assert_eq!(feed(watch(Some(50), true), &text, 7).0, Some(Why::Thinking));
}

/// A loop after a thinking span within its cap: the repeat check catches it.
#[test]
fn together_repeat_after_a_thought() {
    let text = format!("{}a short thought{}{}", open(), close(), looping(2000));
    assert_eq!(
        feed(watch(Some(100_000), true), &text, 7).0,
        Some(Why::Repeat)
    );
}

/// Code that repeats is not a loop, and a `stop` after it still ends the answer.
#[test]
fn together_code_is_not_a_loop_and_the_end_still_reads() {
    let code = format!("```\n{}```\n", "assert add(1, 2) == 3\n".repeat(200));
    let text = format!("{}{code}{STOP}{}", prose(2), prose(40));
    assert_eq!(feed(watch(Some(100_000), true), &text, 7).0, Some(Why::End));
}

/// The chat re-derives a live cut at its settle: what the stream kept is a loop there too.
#[test]
fn together_a_live_repeat_is_found_again_at_the_settle() {
    for n in SIZES {
        let (why, kept) = feed(
            watch(None, true),
            &format!("{}{}", prose(2), looping(2000)),
            n,
        );
        assert_eq!(why, Some(Why::Repeat));
        assert!(
            crate::repeat_check::settle(&kept, &Config::default()).is_some(),
            "chunk {n}"
        );
    }
}

// ---- the one loop ----

fn stream(pieces: Vec<Result<&str, &str>>) -> ProviderStream {
    let items: Vec<Result<ProviderEvent, ProviderError>> = pieces
        .into_iter()
        .map(|p| {
            p.map(|t| ProviderEvent::Token(t.to_string()))
                .map_err(|e| ProviderError::transport(e.to_string()))
        })
        .collect();
    Box::pin(futures_util::stream::iter(items))
}

/// Every token goes to `each`, in order; a stream that ends is read whole.
#[tokio::test]
async fn read_hands_every_token_on() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let s2 = std::sync::Arc::clone(&seen);
    let (text, why) = read(
        stream(vec![Ok("Hello, "), Ok("world.\n")]),
        watch(None, true),
        move |t| {
            let s2 = std::sync::Arc::clone(&s2);
            async move { s2.lock().unwrap().push_str(&t) }
        },
    )
    .await
    .unwrap();
    assert_eq!((text.as_str(), why), ("Hello, world.\n", None));
    assert_eq!(*seen.lock().unwrap(), "Hello, world.\n");
}

/// A thinking cut hands on the span's close as well; a wire error (a stall) passes through.
#[tokio::test]
async fn read_closes_a_cut_span_and_passes_errors() {
    let long = format!("{}{}", open(), "pondering ".repeat(500));
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let s2 = std::sync::Arc::clone(&seen);
    let (_, why) = read(
        stream(vec![Ok(&long), Ok("more")]),
        watch(Some(10), false),
        move |t| {
            let s2 = std::sync::Arc::clone(&s2);
            async move { s2.lock().unwrap().push_str(&t) }
        },
    )
    .await
    .unwrap();
    assert_eq!(why, Some(Why::Thinking));
    assert!(seen.lock().unwrap().ends_with(close()));
    let e = read(
        stream(vec![Ok("a"), Err("stream_stalled")]),
        watch(None, true),
        |_| async {},
    )
    .await;
    assert!(e.unwrap_err().message.contains("stream_stalled"));
}

/// A silent open span past its time ends the read as a thinking cut.
#[tokio::test(start_paused = true)]
async fn read_times_a_silent_span() {
    let pending: ProviderStream = Box::pin(
        futures_util::stream::iter(vec![Ok(ProviderEvent::Token(open().to_string()))])
            .chain(futures_util::stream::pending()),
    );
    let (text, why) = read(pending, watch(Some(10), false), |_| async {})
        .await
        .unwrap();
    assert_eq!(why, Some(Why::Thinking));
    assert!(text.ends_with(close()));
}

// ---- cost ----

/// The work grows with the answer, not its square: 8× the text costs well under 64× the
/// time (all three checks on, one char per token, the worst case).
#[test]
fn cost_is_linear_in_the_answer() {
    let time = |lines: usize| {
        let text = prose(lines);
        let t0 = std::time::Instant::now();
        assert_eq!(feed(watch(Some(10_000_000), true), &text, 1).0, None);
        t0.elapsed().as_secs_f64()
    };
    let (small, big) = (time(400), time(3200));
    assert!(
        big < small * 24.0,
        "8x the text took {:.1}x the time",
        big / small
    );
}
