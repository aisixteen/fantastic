# CLI live tests — `src/tui/e2e/tests/<group>/<id>/`

Run by the KERNEL suite's launcher (`fantastic-e2e`, second discovery root), the
model from its plug (`BACKEND=…`, `e2e/backends`). The fixture is the PRODUCT:
the canvas rig builds `fantastic-tui` with the plug's feature, a
throwaway `FANTASTIC_HOME`, `fantastic canvas` in a fresh dir
(seeded as the product stores it), and drives a real headless Chrome over CDP.
Evidence is the host's own stream (`[<n>] <agent> call <verb>`; the page calls the
agents' own verbs), the disk, the canvas's state (`state`), and the page's DOM (each frame's renderer in its frame body's shadow root).

ARTIFACTS: `src/tui/e2e/runs/<CANVAS_E2E_STAMP or time>/<id>/` — host.log, the
project dir, the page's final DOM, page errors, summary.json. Gitignored; wipe
with `src/tui/e2e/wipe.sh`.

    export VLLM_API_KEY=… && CANVAS_E2E_STAMP=run1 \
      BACKEND=vllm VLLM_ENDPOINT=… FANTASTIC_AI_MODEL=… VLLM_KV_SLOTS=… VLLM_KV_OVERFLOW=… \
      cargo run --manifest-path e2e/Cargo.toml --locked -- --group canvas --lanes 2        # live (+ --free for all)
      cargo run --manifest-path e2e/Cargo.toml --locked -- --group canvas --no-model --lanes 2   # scripted only

GROUPS (#925): one launch runs several cases in order; the reset between cases goes through calls
(page-made agents deleted, storage cleared), and a case that restarts the host runs last. The host
folder's `test.yaml` lists the cases; a member keeps its folder with a `case.rs` and its README.
`--id <case>` runs the whole group.

| host | cases |
|---|---|
| E53 `panel_types` | E53, E53_fit, E54 |
| E68 `html_bundle` | E68, E61 |
| E79 `reload_repaint` | E79, E80, E82, E81 |
| E87 `skins` | E87, E87_fit, E73, E71 |
| E88 `terminal_renderer` | E88, E70 |
| E138 `headless_web` | E138, E139 |
| E155 `store_view` | E155, E156, E275, E93, E78, E56, E306, E351 |
| E157 `chat_view_renders` | E157, E297, E299, E302, E349 |
| E365 `page_leg_view` | scripted, browser: the view of a page connection (`web_ws`) in a cell 300 px wide, then 900: its address, what it serves, its web host and its rights by agent are what its `reflect` and `get_routes` answer; another `route` and other lines in its record show without a reload; the shipped `canvas_ws`, opened from the agents list, says its own; pictures of both sizes in the dark and the day skin | #1465: a view of its own for each agent | scripted |
| E366 `cli_leg_view` | scripted, browser: the view of the coding CLI's connection (`web_mcp`) in a cell 300 px wide, then 900: its protocol, its config file and its rights by agent are what its `reflect` answers; other lines in its record, and a config the leg could not write, show without a reload; pictures of both sizes in the dark and the day skin | #1466: a view of its own for each agent | scripted |
| E158 `sidebar_render` | E158, E89, E90 |
| E276 `canvas_layout` | E276, E277, E278 |
| E280 `chat_hidden_thinking` | E280, E281, E298, E304, E305, E350, E370, E307 |
| E285 `state_capture` | E285 (its states are named runs) |
| E286 `view_group` | E286, E287, E69 |
| E353 `page_details` | E353_newest, E353_finished, E353_steady, E353_goes_on, E353_icon, E353_hidden, E353_folders, E353_opens |

| id | capability | inferred from | kind |
|---|---|---|---|
| E41 `deck_order` | read a two-language deck: order + the gap | bilingual slide decks | live |
| E42 `lay_out` | arrange cells into an ordered row | every project | live |
| E43 `make_panel` | author a working calculator panel | flow docs, a calculator panel | live |
| E44 `bus_wire` | per-pair emit wiring, one source left unwired | instruments → mixer | live |
| E45 `run_service` | start / report / stop a server through exec | a compose control panel, terminals | live |
| E46 `embed_live` | frame a running service in a panel | live web apps as panels | live |
| E47 `pdf_panel` | show a served PDF through a deny-all file leg | PDF docs as panels | live |
| E48 `set_scene` | set the singleton background (stays locked) | a GL background | live |
| E49 `terminal_task` | answer from a canvas terminal (git) | the terminals | live |
| E50 `remember` | tell a fact → restart → reopen the dialog → recall | the html chat view | live |
| E51 `inventory` | inventory a 27-cell canvas by kind, bounded calls | a large canvas (~30 cells) | live |
| E52 `hydrate_scale` | 300 cells render within the bound | a 55 s load regression | scripted |
| E53 `panel_types` | every kind renders and survives reloads | all | scripted |
| E54 `media` | video + audio play, before and after a reload | video cuts, WebAudio | scripted |
| E55 `dev_surface` | an AI builds a reactive dev surface (controls, logs, app, status) | compose control + terminals + webapp | live |
| E56 `dev_reactive` | a reference dev surface reacts to build / run / stop / edit | same | scripted |
| E58 `prototype` | from an EMPTY canvas: a script, the exec agent that runs it, Start/Stop + a live log wired both ways; then a change (count by 10, the last value big) — scored by clicking | owner 2026-10-04: yes/no for the prototyping flow (a garage, no packaging) | live |
| E59 `calc` | behind a SEEDED six-button panel (det, factor, simpson, roots, fib_mod, gcd_lcm) the AI writes `calc.py` + its own `test_calc.py` in one ask; scored by its tests, hidden vectors per function and every button | owner 2026-10-07: can the model write good multi-function code and test it |
| E61 `canvas_cells` | scripted: a bare canvas (nothing floats), a FAKE coding agent first on PATH listed and launched exactly (it echoes), `sidebar` + `canvases` cells, `+ new canvas` opens an empty, isolated peer with its own records, a page bundle in its folder runs | owner 2026-10-08: cells only, flat canvases, coding-agent launchers |
| E62 `mcp_server` | scripted: the lib's fake MCP server; the `mcp connector` tile's form adds it, its view lists the server and its tools, the key is stored in the home (on no record) and sent as Bearer on every request, a tool answers, ⟳ lists again | owner 2026-10-08: MCP servers on the canvas |
| E63 `prompt_file` | scripted (a stub model): `prompt.md` seeded in the prompt_file bridge's folder with the default placeholders, the first pass's block is the default, the AI names the file, an edit is the block after a restart with its id still filled; records never persist through the prompt bridge | owner 2026-10-08: the project's system block |
| E64 `mcp_config` | scripted: a `.mcp.json` (in the mcp_config bridge's folder) with another server (nothing created outside `.fantastic`); after boot it also holds `fantastic` → this binary + `[mcp]`, the other server and key order kept, a reboot leaves it byte-identical, no `mcp_config_error` | owner 2026-10-08: the mcp leg keeps .mcp.json |
| E78 `fit` | scripted: a panel's renderer sizes its frame to what it draws (`ctx.fit`, open point O5) — a 640×360 box (two panels) and a paragraph wrapped at `max_width: 400` — the frame that size, nothing overflowing, the canvas state holding it; a fit of no agent refused | owner 2026-10-13: fit to content, a verb an AI can call | scripted |
| E138 `headless_web` | scripted: after one `canvas` run, `fantastic --headless` in the same folder serves the recorded `web` on its port: the canvas page, the canvas's socket `/canvas_root/ws` (a call answers) and a second agent's route (`static_files`) on the one host | #560: the web host is the core listener | scripted |
| E139 `ws_route` | scripted: the canvas's `canvas_ws` (the catch-all, `/canvas_root/ws`: any verb under `canvas_root`) and a second `web_ws` leg with `route: /page_ws/ws` on one host both connect and call; the second answers as itself | #559: a literal route per page | scripted |
| E142 `bounded_stop` | scripted (a stub model that never answers): SIGTERM with a 10 s model call in flight waits for it (the kernel's record: `completed`) and exits 0, the lock released; a second SIGTERM hurries the stop: the call is `cancelled` soon, and it exits 0, the lock released | #562: a bounded stop | scripted |
| E153 `launcher_seed` | scripted: each kernel mode (`--headless`, `canvas`, `mcp`) in a fresh folder gets the stock tree from the launcher (no `web_loader` / `canvas_garage_loader`); a one-shot (no argument, `send`, a refused line) writes nothing; the test-only embedder example (`examples/embedder.rs`: the launcher plus ONE YAML blueprint) with `--statedir` far from the cwd and `--workdir`: stock tree and its record on disk and in the live `list_agents`, no `.fantastic` in the cwd or the work folder | #555: the launcher seeds | scripted |
| E154 `headless_port` | scripted: `--headless --port N --host 127.0.0.1` moves the recorded `web` onto N and serves its page, a restart with no flags reuses N; a `web` with no port picks a free one once, records it and reuses it | #580: embedders boot through the lib | scripted |
| E155 `store_view` | scripted, browser: a seeded `ram_store.tools` under the canvas is placed, its renderer shows `no rows yet`, and the page has no error (the `dump` shape and verbs are unit tests in fantastic-ram-store) | #505: the store view | scripted |
| E156 `scheduler_view` | scripted, browser: a seeded `scheduler.tools` under the canvas is placed, its renderer shows `nothing scheduled`, and the page has no error (the `list` verb is a unit test in fantastic-scheduler) | #507: the scheduler view | scripted |
| E306 `views_resume` | scripted, browser: a terminal, a file tree, a file's preview and the agents list show what changed while the page could not hear of it: after its socket dropped and came back, after the server dropped events, and (the three cells) after a close and a show; the change is made from outside the page each time (a line the shell prints, a file made, the file written, an agent made) | #1251: view-models that outlive the view | scripted |
| E351 `small_views_resume` | scripted, browser: the credential store's view, an MCP connector's view, a mail agent's view and the kernel list show what changed while the page could not hear of it, as E306's views do; a change is a made-up value set on a declared ref (the view names its field, never the value), a tool the fake MCP server lists from now on, a mail that waits for a person, a kernel that dials in while another goes; a person approves one mail and refuses another on the mail agent's own page | #1251: view-models that outlive the view; #697: the approval | scripted |
| E353 `page_details` | scripted, browser: small promises of the page, each a case: a chat with several pages of old rows opens at its newest message; the end message of an exec job is a muted row with its result laid out; an agent that reports the phase it already has keeps its row in the agent list; the icon the head links is an image; a hidden part of the sidebar stays hidden when the page draws the sidebar again; the folders open in a file tree are open after a reload, a deleted one is not | #351: what only units covered; #217, #222, #983, #984, #989, #1251 | scripted |
| E360 `file_agent_view` | scripted, browser: the view of a file agent (a `file_bridge` with no `view`) in a cell 300 px wide, then 900: its folder, its allowed paths, whether it only reads and its entries are what its `reflect` and `list` answer; a folder opens and closes in place by a click and by the keyboard, a file opens on the canvas; a file made on disk and another `allow` in the record show without a reload; pictures of both sizes in the dark and the day skin | #1460: a view of its own for each agent | scripted |
| E361 `provider_view` | scripted, browser: the one view of the model providers in cells 300 px wide, then 900: an `openai_backend` that is configured (its endpoint, its models, the key's store and ref, its settings are what its `reflect` answers), a `stdio_backend` with a command alone (it names its tokenizer and its model as missing), a `vllm_backend` whose server names the model; another model, endpoint and temperature in the record, and then what was missing, show without a reload; pictures of both sizes in the dark and the day skin | #1461: a view of its own for each agent | scripted |
| E362 `skin_view` | scripted, browser: the view of the skin agent in a cell 300 px wide, then 900: its stock skins, each sample in that skin's own colours, and the one in use are what its `reflect` answers; a click on each and Enter pick it: the record holds it, the view marks it, the page wears it; a pick another caller writes, and none, show without a reload; pictures of both sizes in the dark and the day skin | #1462: a view of its own for each agent | scripted |
| E363 `background_view` | scripted, browser: the same case on the background agent: its backgrounds by name, and the page draws the one picked (the light and an image by css, a scene in its GL) | #1463: a view of its own for each agent | scripted |
| E364 `kernel_view` | scripted, browser: the view of the kernel's root in a cell 300 px wide, then 900: its name, its work folder, its store, the agent that keeps its records and where, and its agents by kind are what its `reflect` answers, and their count is that of the records on disk; an agent made and deleted deep in the tree and another name in the root's record show without a reload; pictures of both sizes in the dark and the day skin | #1464: a view of its own for each agent | scripted |
| E367 `canvas_page_view` | scripted, browser: the view of the canvas page's agent in a cell 300 px wide, then 900: its address, the files its `reflect` names by folder, and a link for each canvas the `canvases` verb answers; a click on a link and Enter on it open that canvas in a new tab; a canvas made, named anew and deleted shows without a reload; the shipped agent opened from the agents list; pictures of both sizes in the dark and the day skin | #1467: a view of its own for each agent | scripted |
| E368 `tui_channel_view` | scripted, browser: the view of the terminal UI's channel in a cell 300 px wide, then 900: the rights it holds, by agent, are its `reflect`'s; another `can` in the record shows without a reload; the shipped channel opened from the agents list; pictures of both sizes in the dark and the day skin | #1468: a view of its own for each agent | scripted |
| E369 `setup_chat` | scripted, browser: the chat `lead` of the shipped tree sets itself up on a stub model server: it speaks first; a message in its input changes nothing; provider, address and key by buttons and its own field; the server's own models; `Apply` makes the provider and the same chat answers with the model; `/setup` and the button say it is already set up, "Go back" leaves it, and one setting changes alone; after a reload it stands as it was; pictures of each step in the dark and the day skin | #1474: a chat is set up inside its own conversation | scripted |
| E158 `sidebar_render` | scripted, browser: the tree cell (the agent list under the canvas) draws the agent list's renderer as the one tree widget: header, agent rows (root, user, files), the Waiting box hidden when empty, the Files switch shows the project's files inside the tree, a click on an agent row opens its view, the open folders survive a reload, the filter; two chats on a stub model driven through the agent states on their real paths, each row's badge checked (Working: thinking, queued, writing, retrying, waiting; Done ✓; Failed ×; Stalled !; Asks you ?; Paused II with the face greyed; resume → no badge) | #608: the one tree widget; #714: agent states | scripted |

The Home page and its host are gone, and the Home twins E83–E86 with them. The canvas twins below
run on the canvas rig like the rows above.

| id | capability | inferred from | kind |
|---|---|---|---|
| E89 `file_tree` | scripted: a live file tree and previewer — a file made, changed and removed on disk shows (tree, pinned preview) without a reload; an AI-style select (`update_agent` of the follower's `path`) moves the selection and a follower renders the Markdown; an agent folder has a badge, its `agent.yaml` and, by the ⇄ chip, the live agent; edit and ⌘S/Ctrl-S reach the disk and another preview; a change on disk under unsaved edits is a loud conflict (nothing overwritten, a save by keys refused, Reload); no watch is left once the cells close (the canvas's `hide`), and none once the view agents are deleted | #106: the file tree, previewer and editor | scripted |
| E93 `reflect_view` | scripted: an agent whose bundle names a `renderer` is drawn by it (the kernel's `renderer {id}` carries the body the frame shows; `update_agent {renderer}` redraws it) | #483: renderers are resolved from the agent | scripted |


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
on "stop" after an answer (so Send interrupted).
Harness lessons: evidence from the host stream and the records, not the cell's
tool lines; a "thinking" bubble or a busy phase pill is never "done"; untrusted
panels render SANDBOXED — out-of-process frames, reached as CDP targets.
