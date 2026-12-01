# CLI live tests — `src/tui/e2e/tests/<group>/<id>/`

Run by the KERNEL suite's launcher (`fantastic-e2e`, second discovery root), the
model from its plug (`BACKEND=…`, `e2e/backends`). The fixture is the PRODUCT:
the canvas rig builds `fantastic-tui` with the plug's feature, a
throwaway `FANTASTIC_HOME`, `fantastic canvas` in a fresh dir
(seeded as the product stores it), and drives a real headless Chrome over CDP.
Evidence is the host's own stream (`[<id>] <page guid>|<agent> call <verb>`),
the disk, and the page's DOM / frames.

ARTIFACTS: `src/tui/e2e/runs/<CANVAS_E2E_STAMP or time>/<id>/` — host.log, the
project dir, the page's final DOM, page errors, summary.json. Gitignored; wipe
with `src/tui/e2e/wipe.sh`.

    cd src/lib/python && export VLLM_API_KEY=… && CANVAS_E2E_STAMP=run1 \
      BACKEND=vllm VLLM_ENDPOINT=… FANTASTIC_AI_MODEL=… VLLM_KV_SLOTS=… VLLM_KV_OVERFLOW=… \
      cargo run --manifest-path e2e/Cargo.toml --locked -- --group canvas --lanes 2        # live (+ --free for all)
      cargo run --manifest-path e2e/Cargo.toml --locked -- --group canvas --only-free --lanes 2   # scripted only

| id | capability | inferred from | kind |
|---|---|---|---|
| E41 `deck_order` | read a two-language deck: order + the gap | gaus_arta, unified_vis | live |
| E42 `lay_out` | arrange cells into an ordered row | every project | live |
| E43 `make_panel` | author a working calculator panel | dara flows, gaus calculator | live |
| E44 `bus_wire` | per-pair emit wiring, one source left unwired | dawee instruments → mixer | live |
| E45 `run_service` | start / report / stop a server through exec | dara Compose Control, terminals | live |
| E46 `embed_live` | frame a running service in a panel | dara :3001 / :8000 / :3002 | live |
| E47 `pdf_panel` | show a served PDF through a deny-all file leg | dara PRD / patent / mockups | live |
| E48 `set_scene` | set the singleton background (stays locked) | dara sunset, unified_vis motif | live |
| E49 `terminal_task` | answer from a canvas terminal (git) | the terminals | live |
| E50 `remember` | tell a fact → restart → reopen the dialog → recall | the html chat view | live |
| E51 `inventory` | inventory a 27-cell canvas by kind, bounded calls | dara (33 cells) | live |
| E52 `hydrate_scale` | 300 cells render within the bound | the dara 55 s regression | scripted |
| E53 `panel_types` | every kind renders and survives reloads | all | scripted |
| E54 `media` | video + audio play, before and after a reload | gaus final cuts, dawee WebAudio | scripted |
| E55 `dev_surface` | an AI builds a reactive dev surface (controls, logs, app, status) | dara Compose + terminals + webapp | live |
| E56 `dev_reactive` | a reference dev surface reacts to build / run / stop / edit | same | scripted |
| E58 `prototype` | from an EMPTY canvas: a script, the exec agent that runs it, Start/Stop + a live log wired both ways; then a change (count by 10, the last value big) — scored by clicking | owner 2026-10-04: yes/no for the prototyping flow (a garage, no packaging) | live |
| E59 `calc` | behind a SEEDED six-button panel (det, factor, simpson, roots, fib_mod, gcd_lcm) the AI writes `calc.py` + its own `test_calc.py` in one ask; scored by its tests, hidden vectors per function and every button | owner 2026-10-07: can the model write good multi-function code and test it |
| E60 `bundle_flow` | a python agent's whole life: double-click → a new bundle + instance + view, live edits of logic (reload) and view (re-render), kept across a restart, copied into a release that lives on its own, then the AI updates the release and overwrites it from the working bundle | owner 2026-10-08: the a–f workflow; the AI must tell the BUNDLE (code) from the AGENT (an instance) |
| E61 `canvas_cells` | scripted: a bare canvas (nothing floats), a FAKE coding agent first on PATH listed and launched exactly (it echoes), `sidebar` + `canvases` cells, `+ new canvas` opens an empty, isolated peer with its own records, a page bundle in its folder runs | owner 2026-10-08: cells only, flat canvases, coding-agent launchers |
| E62 `mcp_server` | scripted: the lib's fake MCP server; the `mcp connector` tile's form adds it, its view lists the server and its tools, the key is stored in the home (on no record) and sent as Bearer on every request, a tool answers, ⟳ lists again | owner 2026-10-08: MCP servers on the canvas |
| E63 `prompt_file` | scripted (a stub model): `prompt.md` seeded in the prompt_file bridge's folder with the default placeholders, the first pass's block is the default, the AI names the file, an edit is the block on the next pass with its id still filled; records never persist through the prompt bridge | owner 2026-10-08: the project's system block |
| E64 `mcp_config` | scripted: a `.mcp.json` (in the mcp_config bridge's folder) with another server (nothing created outside `.fantastic`); after boot it also holds `fantastic` → this binary + `[mcp]`, the other server and key order kept, a reboot leaves it byte-identical, no `mcp_config_error` | owner 2026-10-08: the mcp leg keeps .mcp.json |
| E78 `fit` | scripted: the view's `fit` sizes an html cell to what it draws — a 640×360 box (sandboxed and trusted) and a paragraph wrapped at `max_width: 400` — the frame that size, nothing overflowing, the layout holding it; an unknown id refused | owner 2026-10-13: fit to content, a verb an AI can call | scripted |
| E133 `import_drop` | scripted: a blueprint folder dragged from the file tree onto the canvas or a cell opens the `import blueprint` dialog (`would create 3 agents`) and creates nothing; Cancel sends nothing more; Approve imports under the canvas host (a cell: its backend) and a toast names the ids; a port asks for the agent (`import: bind ports`) and previews again; code is refused as a toast naming `allow_code` | #269: import a blueprint | scripted |
| E138 `headless_web` | scripted: after one `canvas` run, `fantastic --headless` in the same folder serves the recorded `web` on its port: the canvas page, the `canvas_ws` socket (a host call answers) and a second agent's route (`static_files`) on the one host | #560: the web host is the core listener | scripted |
| E139 `ws_route` | scripted: the canvas's `canvas_ws` (catch-all, `/user/ws`) and a second `web_ws` leg with `route: /page_ws/ws` on one host both connect and call; the second answers as itself | #559: a literal route per page | scripted |
| E142 `bounded_stop` | scripted (a stub model that never answers): SIGTERM with the model call in flight exits 0 after the quiet period (≥ 9 s, < 15 s), lock and run file removed; SIGTERM twice exits 1 at once, lock and run file removed | #562: a bounded stop | scripted |
| E153 `launcher_seed` | scripted: each kernel mode (`--headless`, `canvas`, `mcp`) in a fresh folder gets the stock tree from the launcher; a one-shot (no argument, `send`, `import`, a refused line) writes nothing; the test-only embedder example (`examples/embedder.rs`: the launcher plus ONE YAML blueprint) with `--statedir` far from the cwd and `--workdir`: stock tree and its record on disk and in the live `list_agents`, no `.fantastic` in the cwd or the work folder | #555: the launcher seeds | scripted |
| E154 `headless_port` | scripted: `--headless --port N --host 127.0.0.1` moves the recorded `web` onto N and serves its page, a restart with no flags reuses N; a `web` with no port picks a free one once, records it and reuses it | #580: embedders boot through the lib | scripted |
| E155 `store_view` | scripted, browser: a placed `ram_store.tools` shows its rows counted from `tables.rows`, and a real `append` shows in the view with no click (the `appended` event) | #505, #508: the store view | scripted |
| E156 `scheduler_view` | scripted, browser: a real `scheduler.tools` (create, schedule, tick, unschedule) shows its job, its run and last result in the scheduler view | #507: the scheduler view | scripted |
| E158 `sidebar_render` | scripted, browser: the left column draws the sidebar view as the one tree widget: kernel strip, header, agent rows (root, user, files), the Waiting box hidden when empty, the Files switch shows the project's files inside the tree, a click on an agent row opens its view, the open folders survive a reload, the filter; two chats on a stub model driven through the agent states on their real paths, each row's badge checked (Working: thinking, queued, writing, retrying, waiting; Done ✓; Failed ×; Stalled !; Asks you ?; Paused II with the face greyed; resume → no badge) | #608: the one tree widget; #714: agent states | scripted |
| E161 `typed_peer_call` | scripted, browser: `place` to `<page guid>\|view_root` through `user.forward` with x/y/width/height written as text: the page is asked `docs {of: view_root, verb: place, part: schema}` first, receives numbers, and the cell sits at that rect (layout on disk, frame on the page); `x: "far"` is refused on the host by argument name and never reaches the page | #719, #728: a peer call is typed by the peer's schema | scripted |

The `home` group drives the HOME (`HomeRig`): the test-only
host `fantastic-home-host`, the `fantastic canvas` processes it lists, and Chrome
on its `home.html`.

| id | capability | inferred from | kind |
|---|---|---|---|
| E83 `home_list` | scripted: a running, a stopped and a missing fantastic listed in registry order with their names, folders, statuses, last seen and buttons; a path field in a plain tab; the page's root stored through `web_loader` | phase 3 (#47): the Home lists | scripted |
| E84 `home_start_stop` | scripted: Start reaches running (the registry names pid and canvas), a row click opens a live canvas frame, the page's Stop shows stopping then stopped (the registry cleared), Open Folder through a native shell's `pickFolder` | phase 3 (#47): start, stop, open | scripted |
| E85 `home_pages` | scripted: the pill and mod+0/1/2 switch two live canvases with no frame reload, a second tab shows (and moves) the same selection, mod+W closes the shown page and its fantastic runs on, a host restart brings the pages and selection back | phase 3 (#47): pages kept | scripted |
| E86 `home_byo` | scripted: the example client `list.html`, served by the home, lists a running and a stopped fantastic and drives Start and Stop (the registry cleared); `<home>/app/home.yaml` names the host and its port, a native client with no `Origin` header is admitted, a foreign `Origin` gets 403, and the socket cannot add an allowed origin | phase 5 (#50): the reskin contract | scripted |
| E89 `file_tree` | scripted: a live file tree and previewer — a file made, changed and removed on disk shows (tree, pinned preview) without a reload; an AI-style `select` moves the selection and a follower renders the Markdown; an agent folder has a badge, its `agent.yaml` and, by the ⇄ chip, the live agent; edit and ⌘S/Ctrl-S reach the disk and another preview; a change on disk under unsaved edits is a loud conflict (nothing overwritten, `save` refused, Reload); no watch is left once the cells close | #106: the file tree, previewer and editor | scripted |
| E93 `reflect_view` | scripted: a host bundle agent with an html `view` is drawn from its reflect (the cell shows the body its reflect carries; a changed view redraws it) | #483: renderers are resolved from `reflect` | scripted |
| E125 `export_import` | scripted: export a three-level subtree through a real kernel: a blueprint folder with ports and no secrets, then import it under a new parent (fresh ids, bound ports, equal records) | #268: export a subtree as a blueprint | scripted |
| E126 `export_root_verb` | scripted: the kernel root answers export_subtree too: the same folder byte for byte as through user, bad paths and unknown ids refused | #268: export a subtree as a blueprint | scripted |
| E127 `export_cell_menu` | scripted: right-click a cell head and pick Export…: a blueprint folder appears; a cell with no host agent says so | #268: export a subtree as a blueprint | scripted |
| E128 `export_tui` | scripted: the TUI `/export <path>` writes the selected agent and everything under it; `..` and a missing path are refused on screen | #268: export a subtree as a blueprint | scripted |
| E129 `export_owned_files` | scripted: a subtree with owned files (html view, directive, folder bundle): files beside the blueprint equal their sources, code marked, import gated by allow_code | #268: export a subtree as a blueprint | scripted |
| E130 `import_twice` | scripted: `import_subtree` on a hand-written blueprint — the preview names the ids, what each reaches and the ports and creates nothing; the approved call makes three agents (`*_1`) with parents right and the new lead holds lines on scout_1 and memory2; no target's record changes; a second import is an independent copy (`*_2`); an unbound port is refused | #269: import a blueprint | scripted |
| E131 `import_refusals` | scripted: a key in a blueprint is `secret_found` (never echoed), code is `code_not_allowed` until `allow_code: true` lets the same folder in, `"true"` as a string is not a yes, a missing `blueprint.yaml` is `not_found`, a line or a create the importing leg does not hold is refused naming what it lacks; each leaves the home as it was | #269: import a blueprint | scripted |
| E132 `import_cli` | scripted: `fantastic import` is attach-only (no kernel: exit 1, nothing started), a bad line exits 2 with the usage, off a terminal it previews and creates nothing, on a pty it asks `approve? [y/N]` (`n` nothing, `y` imports and names the ids; skipped on Windows), `--bind … --approve` imports, refusals print `refused (reason)` and exit 1 | #269: import a blueprint | scripted |


## Results — 2026-10-01, vLLM qwen3.8-27b, 2 lanes (the latest run of each)

PASS 16 / 18: E40–E48, E50–E54, E56, E57 (E47 by its record: the PDF's own bytes
embedded as `data:`; rescored after the scorer learned that form).
FAIL, the model's own: **E49** (it `start`ed a new job on the terminal's exec
agent instead of `write`-ing to the running shell, then stopped to ask before
widening `allowed` itself) · **E55** (three runs: 5, 1, 0 of the 5 cells
within the time — the surface is the hardest ask).

What the runs fixed in the PRODUCT: a hydrated page never said `hello` (lib ts,
kernel session) · a cell's `bytes` body arrives as raw bytes over the bridge
(decoded now) · `to` is ai_core's routing tag (`wire` takes sender/receiver) ·
the AI needs the canvas verbs on page cells (operand gating) · the background's
contract stated + compiled before it is stored · the AI cell's button stayed
on "stop" after an answer (so Send interrupted) · the set-up form forgot its
fields after a write (so no saved set-up could be saved) · saved set-ups were checked
as full agent records (demanding `memory_store_id`).
Harness lessons: evidence from the host stream and the records, not the cell's
tool lines; a "thinking" bubble or a busy phase pill is never "done"; untrusted
panels render SANDBOXED — out-of-process frames, reached as CDP targets.
