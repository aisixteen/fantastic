# `tui` — the `fantastic` shell, keyboard-driven in a PTY

The shell binary driven by a **scripted keyboard** in a pseudo-terminal, using
the shell's own rig (`src/tui/e2e/screenshot.rs`), which renders the screen
through vt100 into text frames. No model.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id tui --lanes 999
FANTASTIC_BIN=/path/to/fantastic FANTASTIC_TUI_RIG=/path/to/screenshot cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id tui
```

| run | proves |
|---|---|
| `attract-leave` | the intro shows the block title, and leaving it without a key writes **nothing** — no `.fantastic` at all (the explicit init gate) |
| `init` | one key inits from `blueprint.yaml`: the live tree shows every blueprint agent, the `mcp` leg under `web` included; Ctrl-C ×2 exits 0 with the lock released and records and the memory store `memory.db` on disk |
| `rehydrate` | the same dir skips the intro, shows the tree straight away, and the store's rows grow in the same `memory.db`; `mcp` opens in the default view (its `LINES · may reach` and verbs) |
| `terminal` | `t` opens `$SHELL` below the page as the agent `term`; typed keys reach it in order (`hi-42` from the shell's own arithmetic); `t` closes it and its record is deleted |
| `sidebar` | `v` flat (`# name` channels, `+ 2 system`), `<` the rail of tiles, `>` back, `v` the tree again |
| `setup` | `+ add an ai agent` opens the four-field page; with no backend linked it says so, and WRITE THE RECORD is refused in place (`missing: id, handler, model`) |
| `mouse` | the rig sends a real SGR mouse click on a sidebar row; the row is selected and opened (panels are boxed) |
| `kernels_removed` | the kernel list's record removed (the sidebar still names it): the agent list still draws, and no kernel tile does (#871) |
| `agents_removed` | the kernel list back, the agent list's record removed: the kernel list still draws its tiles, and no tree row does (#871) |

`FANTASTIC_BIN` / `FANTASTIC_TUI_RIG` run any binary and rig; otherwise the runner builds
`src/tui` (the binary and the rig) into `src/target/e2e`. The runner is `e2e/src/tui/`;
`scenario.yaml` is its script.
