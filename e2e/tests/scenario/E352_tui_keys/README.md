# `tui_keys` — the terminal UI's keys, an agent's own view, an answer as it is written

The shell binary driven by a **scripted keyboard** in a pseudo-terminal, using the
shell's own rig (`src/tui/e2e/screenshot.rs`), like `E16_tui`. No model and no key: the chat talks to a scripted vLLM server
(`e2e/src/mocks`), whose answers are in `scenario.yaml` too (`mock:`, `replies:`).

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id E352_tui_keys --lanes 999
```

| run | proves |
|---|---|
| `palette` | `@` and `/` open their palettes in the composer; Backspace keeps a palette open until its trigger is gone and closes it with the trigger (#512) |
| `scrolled_back` | a conversation longer than its panel, scrolled up, holds its place and shows `↓ new` while a question and its answer arrive below; End goes back to the last row and the mark is gone (#1242) |
| `own_view` | an agent whose record holds a `view.ratatui` is drawn with it and not with the default view; one whose view does not parse shows the refusal, which names the block and what it lacks (#453) |
| `streamed` | a chat's answer is on the screen while it is written: the first line is shot before the server sends the rest (#1026) |
| `asked` | a chat asks the person three questions (#1260): the first two are one block where they were asked, the third stands after the person's message; one that comes while the person types moves nothing; Ctrl-N goes to the first, a number picks an answer, `n` goes on, Enter opens the answer field; an answered one folds to a line, and the model's next request carries each answer with its `re` |

In `asked` each frame that shows the row's counter is shot at a moment the script fixes: the chat is
at rest, or its answer is held until the frame is taken (`rest_after`). A wait that runs out is told
in the log at once.

When a frame's check fails, the failure tells when the frame was shot and when each held rest of an
answer (`rest_after`) was let go, in seconds from the run's start (#1424).

The runs share one work directory, in this order. `scenario.yaml` is the script; the runner is `e2e/src/tui/`.
