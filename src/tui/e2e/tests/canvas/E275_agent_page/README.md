# E275 · agent_page — any agent with a renderer opens as a page at its URL

Free (`costs: free`, no model). A `ram_store` is made under the canvas (its bundle declares a
renderer, and it is not a canvas); the page is opened at `?canvas=<its id>` instead of the canvas.

**PASS** when every check holds:

| check | what |
|---|---|
| 0 | the store is made |
| 1 | the page draws the store's own view (`no rows yet`), full page |
| 2 | it is the agent's page, not a canvas (no `#canvas`, no frame) |
| 3 | a real `append` shows by itself (`OWNERS · 1 · 2 rows`): the agent's emits reach this page's socket (`/<id>/ws`) |
| 4 | no page error |
