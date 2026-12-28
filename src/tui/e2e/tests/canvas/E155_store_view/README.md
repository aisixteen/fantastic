# E155 · store_view — the canvas store view over an empty `ram_store.tools`

HOST of the Renderers group (#925): `probe.rs` runs, on ONE launch, the cases its `test.yaml` lists under `cases:`, in order, each reset by calls and each its own pass or fail:

| case | what | made by |
|---|---|---|
| E155 | the store view over an empty store (this folder's `case.rs`, below) | seeded at the launch |
| E156 | the scheduler view: `nothing scheduled` | seeded at the launch |
| E275 | an agent's own page draws at its URL | seeded at the launch |
| E93 | a panel's view drawn from its reflect | the page's `create` in the case |
| E78 | a panel sizes its frame (`ctx.fit`), in each run of its registry entry | the page's `create` in the case |
| E56 | a reference dev surface reacts to build / run / stop | `dev` and five panels with lines, seeded at the launch |
| E306 | a terminal, a file tree, a file's preview and the agents list show what changed while the page could not hear of it | the page's `create` in the case |
| E351 | the credential store's view, an MCP connector's view, a mail agent's view and the kernel list show what changed while the page could not hear of it; a person approves a mail on the mail agent's page | seeded at the launch, its fake MCP server and its mail server up from then on |

The reset before each case deletes what the last case's `create` calls made and hides every cell but the case's own (E155's, E156's, E275's and E351's cells all sit at 40,40); each case closes its last page with the origin's storage cleared, so the next case opens a fresh page. Every check keeps its member's name, prefixed `<case id>: `.

## E155: the store view

Scripted, no model, with a browser (`costs: free`). #505: a seeded store cell is placed, its renderer shows `no rows yet`, and the page has no errors. This needs the whole product because the renderer JS has no unit harness, so the empty-text render needs a page.

A `ram_store.tools` agent is seeded under the canvas (the canvas places it; its frame draws the store bundle's renderer in a shadow root). Then:

| check | what |
|---|---|
| 0 | the store's cell is placed; the view reads the empty store: `no rows yet` |
| r1 | #1251: a row appended while the page's socket is down is counted once the socket is back |
| r2 | #1251: a row whose event the page never got is counted once the page is told events were dropped |
| r3 | #1251: a row appended while the cell is closed is counted when the cell is shown again |
| 5 | no page error |

r1 to r3 start from a row appended with the page listening (drawn live); every row is appended from outside the page.

The `dump` shape (`tables.rows`) is a unit test of fantastic-ram-store.
