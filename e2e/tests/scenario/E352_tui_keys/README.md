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

When a frame's check fails, the failure tells when the frame was shot and when each held rest of an
answer (`rest_after`) was let go, in seconds from the run's start (#1424).

The runs share one work directory, in this order. `scenario.yaml` is the script; the runner is `e2e/src/tui/`.
