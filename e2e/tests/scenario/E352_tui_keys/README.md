# `tui_keys` — the terminal UI's keys, an agent's own view, an answer as it is written

The shell binary driven by a **scripted keyboard** in a pseudo-terminal, using the
shell's own rig (`src/tui/e2e/screenshot.rs`), like `E16_tui`. No model and no key.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id E352_tui_keys --lanes 999
```

| run | proves |
|---|---|
| `palette` | `@` and `/` open their palettes in the composer; Backspace keeps a palette open until its trigger is gone and closes it with the trigger (#512) |

`scenario.yaml` is the script; the runner is `e2e/src/tui/`.
