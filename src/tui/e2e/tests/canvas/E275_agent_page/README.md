# E275 · agent_page — any agent with a renderer opens as a page at its URL

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E275: <check>`; its store is seeded at the group's launch (check 0: the canvas holds it, placed).

Free (`costs: free`, no model). A `ram_store` is seeded under the canvas (its bundle declares a
renderer, and it is not a canvas); the page is opened at `?canvas=<its id>` instead of the canvas.

**PASS** when every check holds:

| check | what |
|---|---|
| 0 | the store is made |
| 1 | the page draws the store's own view (`no rows yet`), full page |
| 2 | it is the agent's page, not a canvas (no `#canvas`, no frame) |
| 4 | no page error |
