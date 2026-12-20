# E139 · ws_route — a second `web_ws` leg with a literal `route` beside the canvas's catch-all

Runs as a case of E138's group (#925): `E138_headless_web/probe.rs` hosts it on one launch; `--id E139` runs that group, and the checks are named `E139: <check>`.

Scripted, no model, no browser (`costs: free`). #559: `web_ws` takes one optional `route` (a literal mount path); without it the leg is the host's one catch-all `/{host_id}/ws`, and a second catch-all leg is refused.

One `canvas` run records `web`, `canvas_ws` (the catch-all, `/{host}/ws`; the canvas page's socket is `/canvas_root/ws`); a second leg `page_ws` with `route: /page_ws/ws` is seeded under the same `web` (beside E138's records); then the group's one `fantastic --headless` runs in the same folder.

**PASS** when every check holds:

| check | what |
|---|---|
| a1 | web boots with the two `web_ws` legs: the canvas page answers 200 |
| a2 | the canvas's catch-all works: a call through `/canvas_root/ws` answers (the canvas's `state`: its id, no error; a plain `reflect` there is refused, kept as evidence) |
| b1 | the literal route answers as its own leg: a `reflect` call on `/page_ws/ws` returns `id: page_ws`, `path_pattern: /page_ws/ws` |
| b2 | the log after the headless start has no `a second catch-all` refusal |
