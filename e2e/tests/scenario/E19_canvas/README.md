# E19 · the canvas — every cell an agent under the canvas

**Costs:** free. No model runs. A real headless Chrome is driven over CDP.

The canvas is a thin web UI. The page holds no store, no agents and
no AI; it calls the agents' own verbs. Every cell is an AGENT, a
child of the canvas (`canvas_root`, under the root): a terminal cell is an exec agent
(`shell: "login"`) drawn by its bundle's renderer, the page's xterm in the frame body's
shadow root. Where a cell sits (and hidden/min/max/pin) is the canvas's own state in
`memory`; the canvas rehydrates it at boot, dropping the entries of agents that
are gone. The agent lives its own life: the page connecting, leaving or reloading
never touches it.

| run | proves |
|---|---|
| `first-load` | the host tree is the blueprint's (`canvas_root` under the root, `canvas_page` and `canvas_ws` under `web`, `static_files` under `files`); there is no page store (`.fantastic/web`) and no page loader; no cells |
| `spawn-terminal` | a double click creates an exec agent under the canvas (the cell IS the agent, never beside the canvas under the root); `echo hi-$((6*7))` prints `hi-42` |
| `page-reload` | the page leaves and comes back with the host up: the same agent, its shell state intact (`export FC_MARK=7`, confirmed before leaving → `mark-77` after). If the confirmation is not drawn in time, the failure tells the end of the terminal's text and the exec agent's own last lines (#1424) |
| `move` | a drag moves the cell: the canvas state's `x`/`y` change; nothing is duplicated |
| `restart` | the host stops (lock released) and restarts; a different `--port` is refused first (creation-only, exit 2); the canvas state holds the one cell under `canvas_root`; the shell comes back STOPPED and ▶ starts it (`again-42`); the position is kept; the headless stdout is the message stream (`[<id>] <agent> <kind>` lines, no escapes) |
| `lost-backend` | the agent's folder is removed while the host is down: the canvas drops its entry at boot; nothing is respawned, no frame |
| `spawn-again` | a double click makes a fresh exec agent under the canvas |
| `close` | Shift+✕ deletes the agent: its folder and its frame go |
| `orphan` | a fresh cell's folder removed while the host is down: no cell and no frame after the boot |
| `exit-closes` | `exit` in a fresh terminal: its frame leaves the page; the exec agent lives on under the canvas |
| `restart-empty` | after another restart the canvas holds that one agent and no frame comes back |
| `hide` · `hidden-reload` | ✕ hides a fresh cell: the frame goes, the agent and its record stay; still hidden after a reload |
| `shown-after-reload` · `shift-delete` · `menu-delete` | a new cell shows beside the hidden ones; Shift+✕ and the head's right-click Delete delete it |
| `show-picked` | a file tree placed, then a hidden cell shown again by the canvas's `show` (the page's control): its frame is back where it was and typed output lands (`shown-25`) |

Runner: `e2e/src/browser/canvas.rs` (the scenario player). Host: the product,
`fantastic canvas` (its first boot's web host binds a port the OS picks and records it;
the restart serves on the recorded one). Page: the canvas app `src/tui/web/canvas`, embedded in the
binary, opened at `/canvas_page/file/index.html?canvas=canvas_root`.

    cargo run --manifest-path e2e/Cargo.toml --locked -- --id canvas
