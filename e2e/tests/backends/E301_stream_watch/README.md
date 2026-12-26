# `stream_watch` (E301) — the stream's checks, alone and together (#1192)

No model, `costs: free`, Rust lane. The shared vLLM mock plays the model on a slow stream
(12 characters a frame, a frame every 2 ms); the kernel's own `openai_backend` provider and
one `ai_chat.tools` chat per case, over `web_rest`. Each case reads the requests the mock
got and how long the pass took.

Alone:
- **end**: a `done` mid-answer ends it: one request, the text after the done never stored.
- **thinking**: a thought past the chat's cap (half its provider's `max_tokens`, #632): asked again with the
  thinking note.
- **repeat**: a looping answer (`repeat_check: {all_models: {}}`) is dropped early (far
  sooner than its whole stream) and asked again as a wrong call is: its answer, then the
  note naming the repeat. So is one of a few short sentences in an ever new order (90 of them,
  946 characters: no stretch of `chunk_chars` comes `repeats` times). A call on one line of
  15,000 characters, a table in it that names one file in each row, runs and is not asked again.
  The same sentence seven times right after itself is asked again, three times is taken (#1363).
- **from answer to answer** (#1363): twelve answers in a row with one same sentence, the same
  call and the same reply all run, and the note comes with the reply to the fifth and to the
  tenth; in a chat with no `repeat_check` nothing is told.
- **off / override**: no `repeat_check`, or `repeats: 0` on the model: the loop runs to its end.
- **max_loops**: `max_loops: 2`, two loops in a row: the pass fails with the
  `repeat_check` error.

Together:
- a `done` before a loop: the end wins, no note;
- a loop inside a thought past its cap: the thinking cut wins (its note, not the repeat's);
- a short thought, then a loop: the repeat check catches it.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id stream_watch --lanes 1
```
