//! The protocol pieces on their own: the request and reply lines, the stop strings, the
//! decode, and a session over in-process pipes standing in for the engine.

use super::engine::*;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[test]
fn reply_lines_parse() {
    assert_eq!(parse_line("T 42"), Line::Token(42));
    assert_eq!(parse_line("T 42\r"), Line::Token(42));
    assert_eq!(parse_line("DONE"), Line::Done);
    assert_eq!(parse_line("DONE eos"), Line::Done);
    assert_eq!(parse_line("T x"), Line::Other("T x".to_string()));
    assert_eq!(parse_line("ERR oops"), Line::Other("ERR oops".to_string()));
}

#[test]
fn the_request_line_is_gen_max_new_pairs_then_ids() {
    let params = vec![
        ("temperature".to_string(), "0.7".to_string()),
        ("top_k".to_string(), "20".to_string()),
    ];
    assert_eq!(
        gen_line(64, &params, &[1, 2, 3]),
        "GEN 64 temperature=0.7 top_k=20 1 2 3\n"
    );
    assert_eq!(gen_line(5, &[], &[9]), "GEN 5 9\n");
}

#[test]
fn stop_strings_hold_a_possible_start_and_cut_at_the_first_match() {
    let mut s = Stops::new(vec!["</end>".to_string(), "STOP".to_string()]);
    assert_eq!(
        s.push("hello </e"),
        ("hello ".to_string(), false),
        "a possible start is held"
    );
    assert_eq!(
        s.push("x>"),
        ("</ex>".to_string(), false),
        "not a stop: let out"
    );
    assert_eq!(s.push("a ST"), ("a ".to_string(), false));
    assert_eq!(
        s.push("OP tail"),
        (String::new(), true),
        "the match ends the text before it"
    );

    let mut s = Stops::new(vec!["b".to_string(), "abc".to_string()]);
    assert_eq!(
        s.push("xabc"),
        ("x".to_string(), true),
        "the earliest match wins (`abc` at 1, before `b` at 2)"
    );

    let mut s = Stops::new(vec![String::new()]);
    assert_eq!(
        s.push("free"),
        ("free".to_string(), false),
        "an empty stop is no stop"
    );

    let mut s = Stops::new(vec!["STOP".to_string()]);
    assert_eq!(s.push("end ST"), ("end ".to_string(), false));
    assert_eq!(s.finish(), "ST", "the held end goes out at the reply's end");
}

/// A byte-level tokenizer: one id per byte, `<|x|>` a special token.
fn byte_tokenizer() -> tokenizers::Tokenizer {
    use tokenizers::models::bpe::{Vocab, BPE};
    use tokenizers::pre_tokenizers::byte_level::ByteLevel;
    let mut alphabet: Vec<char> = ByteLevel::alphabet().into_iter().collect();
    alphabet.sort_unstable();
    let vocab: Vocab = alphabet
        .iter()
        .enumerate()
        .map(|(i, c)| (c.to_string(), i as u32))
        .collect();
    let mut tok = tokenizers::Tokenizer::new(
        BPE::builder()
            .vocab_and_merges(vocab, Vec::new())
            .build()
            .unwrap(),
    );
    tok.with_pre_tokenizer(Some(ByteLevel::default().add_prefix_space(false)));
    tok.with_decoder(Some(ByteLevel::default()));
    tok.add_special_tokens(&[tokenizers::AddedToken::from("<|x|>", true)]);
    tok
}

#[test]
fn a_character_split_over_two_tokens_goes_out_whole_and_special_tokens_are_kept() {
    let tok = byte_tokenizer();
    let ids = tok.encode("aé<|x|>", false).unwrap().get_ids().to_vec();
    assert_eq!(
        ids.len(),
        4,
        "a, the two bytes of é, the special token: {ids:?}"
    );
    let mut d = Detok::new();
    assert_eq!(d.step(&tok, ids[0]).unwrap().as_deref(), Some("a"));
    assert_eq!(
        d.step(&tok, ids[1]).unwrap(),
        None,
        "half a character waits"
    );
    assert_eq!(d.step(&tok, ids[2]).unwrap().as_deref(), Some("é"));
    assert_eq!(d.step(&tok, ids[3]).unwrap().as_deref(), Some("<|x|>"));
    assert_eq!(d.finish(&tok).unwrap(), "");
}

#[test]
fn a_cut_character_still_goes_out_at_the_end() {
    let tok = byte_tokenizer();
    let ids = tok.encode("é", false).unwrap().get_ids().to_vec();
    let mut d = Detok::new();
    assert_eq!(d.step(&tok, ids[0]).unwrap(), None);
    assert_eq!(
        d.finish(&tok).unwrap(),
        "\u{FFFD}",
        "what the engine sent, decoded lossily"
    );
}

/// A session whose engine side is `script` written up front; the writes it gets are
/// returned by the handle.
fn session_over(script: &str) -> (Session, tokio::io::DuplexStream) {
    let (engine_out, ours_in) = tokio::io::duplex(1 << 16);
    let (ours_out, engine_in) = tokio::io::duplex(1 << 16);
    let script = script.to_string();
    tokio::spawn(async move {
        let mut w = engine_out;
        w.write_all(script.as_bytes()).await.unwrap();
        // keep the pipe open: the session reads up to what it needs
        std::future::pending::<()>().await;
    });
    (
        Session::over(
            Box::new(ours_in),
            Box::new(ours_out),
            Default::default(),
            None,
        ),
        engine_in,
    )
}

const CMD: &[String] = &[];

#[tokio::test]
async fn lines_before_ready_are_skipped_and_an_owed_reply_is_read_off() {
    let (mut s, _input) = session_over("booting\nmore load output\nREADY\nT 1\nT 2\nDONE\nT 3\n");
    s.ready(CMD, Duration::from_secs(5)).await.unwrap();
    s.owed = true;
    s.settle(CMD, Duration::from_secs(5)).await.unwrap();
    assert!(!s.owed);
    assert_eq!(
        s.next_line(CMD, Duration::from_secs(5))
            .await
            .unwrap()
            .as_deref(),
        Some("T 3"),
        "the next reply's line is left"
    );
}

#[tokio::test]
async fn an_engine_that_ends_before_ready_is_an_error_quoting_its_output() {
    let (engine_out, ours_in) = tokio::io::duplex(1024);
    let (ours_out, _engine_in) = tokio::io::duplex(1024);
    tokio::spawn(async move {
        let mut w = engine_out;
        w.write_all(b"cannot load weights.bin\n").await.unwrap();
    });
    let mut s = Session::over(
        Box::new(ours_in),
        Box::new(ours_out),
        Default::default(),
        None,
    );
    let err = s.ready(CMD, Duration::from_secs(5)).await.unwrap_err();
    assert!(
        err.message.contains("exited before READY")
            && err.message.contains("cannot load weights.bin"),
        "{}",
        err.message
    );
}

#[tokio::test(start_paused = true)]
async fn a_quiet_engine_stalls_after_the_idle_window() {
    let (mut s, _input) = session_over("READY\n");
    s.ready(CMD, Duration::from_secs(5)).await.unwrap();
    let err = s.next_line(CMD, Duration::from_secs(5)).await.unwrap_err();
    assert!(
        err.is_transient() && err.message.contains("stream_stalled"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn a_broken_line_while_reading_off_is_an_error() {
    let (mut s, _input) = session_over("READY\nT 1\nwhat\n");
    s.ready(CMD, Duration::from_secs(5)).await.unwrap();
    s.owed = true;
    let err = s.settle(CMD, Duration::from_secs(5)).await.unwrap_err();
    assert!(
        err.message.contains("outside the protocol") && err.message.contains("what"),
        "{}",
        err.message
    );
}

/// A session over an engine that prints `output` and exits.
fn session_that_exits_after(output: &'static [u8]) -> (Session, tokio::io::DuplexStream) {
    let (engine_out, ours_in) = tokio::io::duplex(1024);
    let (ours_out, engine_in) = tokio::io::duplex(1024);
    tokio::spawn(async move {
        let mut w = engine_out;
        w.write_all(output).await.unwrap();
    });
    (
        Session::over(
            Box::new(ours_in),
            Box::new(ours_out),
            Default::default(),
            None,
        ),
        engine_in,
    )
}

#[tokio::test]
async fn an_engine_that_exits_while_an_owed_reply_is_read_off_is_the_link() {
    let (mut s, _input) = session_that_exits_after(b"READY\nT 1\n");
    s.ready(CMD, Duration::from_secs(5)).await.unwrap();
    s.owed = true;
    let err = s.settle(CMD, Duration::from_secs(5)).await.unwrap_err();
    assert!(
        err.is_transient() && err.message.contains("exited mid-reply"),
        "{}",
        err.message
    );
    assert!(s.owed, "the reply was never read to its end");
}

#[tokio::test]
async fn output_that_cannot_be_read_is_the_link() {
    // a line that is no text: the read itself fails
    let (mut s, _input) = session_that_exits_after(b"READY\nT \xff\n");
    s.ready(CMD, Duration::from_secs(5)).await.unwrap();
    let err = s.next_line(CMD, Duration::from_secs(5)).await.unwrap_err();
    assert!(
        err.is_transient() && err.message.contains("reading the engine"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn send_writes_the_line_and_marks_the_reply_owed() {
    use tokio::io::AsyncBufReadExt;
    let (mut s, input) = session_over("READY\n");
    s.send(CMD, "GEN 1 5\n").await.unwrap();
    assert!(s.owed);
    let mut lines = tokio::io::BufReader::new(input).lines();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("GEN 1 5"));
}
