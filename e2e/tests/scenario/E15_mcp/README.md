# `mcp` — `fantastic mcp`, the stdio leg, scripted end to end

The product binary's MCP face, driven by a **scripted MCP client**. No model,
and no Claude Code: a human plugs the binary into their own client with
`claude mcp add`, but a test never automates Claude Code (TOS).

```sh
# free: no BACKEND needed
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id mcp --lanes 999
# against any binary
FANTASTIC_BIN=/path/to/fantastic cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id mcp
```

## What it proves

| run | proves |
|---|---|
| `create` | a fresh dir inits from the blueprint, which seeds the leg (`user/web/mcp`, one line: `create` on `canvas_root`); `initialize` answers **2025-11-25**; `tools/list` is exactly `reflect`, `send`; the leg sees only the canvas, so the zero-arg reflect of the root (`kernel`), a reflect of the system `files`, a read through it, a field write (`update_agent readonly`), a `delete_agent` of it and a `run` on `exec` are each the unknown answer (`unknown_agent`, "no agent 'kernel'" / "no agent 'files'" / "no agent 'exec'"); the leg makes its own file bridge under `canvas_root` (its line names file bridges and MCP servers only, so a command runner's create is refused `not_allowed`), reads its docs with `reflect part=docs`, and does a real `read_stream` through its bridge; a shape error names `payload.type`; an unknown method is `-32601`; on EOF the process exits 0, the lock is released, the leg's record carries exactly its `canvas_root` line, `files`'s record names no line on the leg, and the memory store `memory.db` is on disk — and no `messages.yaml`/`ledger.json` |
| `rehydrate` | the same dir, no flags: binds to the existing leg (one record, not two), reads again, and the store's rows GREW in the same `memory.db` |
| `refuse-flags` | a creation flag on an existing leg exits 1 naming `update_agent`, and still releases the lock |

## Not here, and where it is

The **bound** (a call that outlasts `settle_bound_ms` answers `{status:"running",
pid}` and keeps going) and **cancellation** need a verb that blocks. No shipped
agent has one, and a test-only bundle does not belong in the product binary.
Both are pinned in the `fantastic-web-mcp` crate's own integration test, against
a real kernel with a sleeping test bundle.

## The binary

`FANTASTIC_BIN` runs any `fantastic`. Without it the runner builds `src/tui` and uses
`src/target/debug/fantastic`, the thing under test. The runner is `e2e/src/mcp/`;
`scenario.yaml` is its script.
