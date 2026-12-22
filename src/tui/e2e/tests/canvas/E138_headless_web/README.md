# E138 · headless_web — a recorded `web` host listens under `--headless`

Scripted, no model, no browser (`costs: free`). #560: `web` is the core listener, booted in every mode.

This folder hosts the HEADLESS GROUP (#925): its `test.yaml` lists the cases under `cases:`, all on one launch, each its own pass or fail; `--id E138` or `--id E139` runs the group.

| case | what | budget |
|---|---|---|
| E138 | the recorded `web` serves the canvas page, the canvas socket and `static_files` (`case.rs` here) | 120 s |
| E139 | the canvas's catch-all socket and a second `web_ws` leg's literal route both call (`../E139_ws_route/case.rs`) | 120 s |

The launch: one `canvas` run records `web` and the canvas agents; with the host stopped, E138's `note.txt` is allowed on `static_files` and E139's leg `page_ws` (`route: /page_ws/ws`) is seeded under the same `web`; then ONE `fantastic --headless` runs in the same folder. No reset between the cases: both only read over HTTP and the sockets. Every check is named `<case id>: <check>`.

**E138 PASSES** when every check holds:

| check | what |
|---|---|
| a1 | headless serves the recorded `web` on its port: the canvas page answers 200 with HTML |
| a2 | a declared route works: a call through the canvas's socket `/canvas_root/ws` answers (the canvas's `state`: its id, no error) |
| b1 | a second agent's route on the same host: `static_files` serves a file that was allowed on it |
| b2 | the headless start names the page its recorded host serves (#1296): one `fantastic: the canvas:` line, on the recorded port |
