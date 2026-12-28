# E351 · small_views_resume — the credential store, an MCP connector and the kernel list show what changed while the page could not hear of it

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E351: <check>`; its two cells are seeded at the group's launch.

Scripted, no model, with a browser (`costs: free`). #1251: each web view draws from a view-model that reads its agent again when the page's socket comes back and when the server says it dropped events, and is made anew when its frame mounts again. This needs the whole product because the page's socket and the kernel's events meet a view's re-read only in a real page.

A credential store and an MCP connector are cells of the canvas; the connector reads its key from that store and its tools from the fake MCP server (`e2e/src/mocks/mcp.rs`, which E95 and E62 use too). Every change is made from outside the page. For the store it is a made-up value `set` on a declared ref, which brings the name of its field to the view. For the connector it is one more tool the server lists, and the agent's `boot`, which lists again. For the kernel list a kernel dials in and the one before it goes away.

| check | what |
|---|---|
| 0 | the store's refs and the connector with no tool are drawn |
| credentials r1, mcp r1 | a change made while the page's socket is down shows once the socket is back |
| credentials r2, mcp r2 | a change whose event the page never got shows once the page is told events were dropped |
| credentials r3, mcp r3 | a change made while the cell is closed (the canvas's `hide`) shows when the cell is shown again |
| credentials 4 | the store's view names every field and holds no value, in its text or its markup |
| kernel list r1, r2 | the kernel that came is a row and the one that went is not, after the socket was down and after dropped events |
| 5 | no page error |

The kernel list is no cell and its part of the sidebar stays mounted when hidden, so it has no r3. The mail view is not here: the program that serves the canvas page (`fantastic-tui`) does not register `mail.tools`. The view-models' own rules are JS units (`src/tui/web/canvas/tests/`).
