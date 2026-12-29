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
| `sidebar` | `v` flat (`# name` channels, `+ 2 system`), `<` the rail of tiles, `>` back, `v` the tree again |
| `mouse` | the rig sends a real SGR mouse click on a sidebar row; the row is selected and opened (panels are boxed) |
| `attach_far` | a kernel already runs headless on a far state folder; `fantastic` with the same `--statedir` attaches to it as a thin client, which says that the kernel runs `without a terminal view` and exits 0, never a blank screen (#210) |
| `kernels_removed` | the kernel list's record removed (the sidebar still names it): the agent list still draws, and no kernel tile does (#871) |
| `agents_removed` | the kernel list back, the agent list's record removed: the kernel list still draws its tiles, and no tree row does (#871) |

`FANTASTIC_BIN` / `FANTASTIC_TUI_RIG` run any binary and rig; otherwise the runner builds
`src/tui` (the binary and the rig) into `src/target/e2e`. The runner is `e2e/src/tui/`;
`scenario.yaml` is its script.
