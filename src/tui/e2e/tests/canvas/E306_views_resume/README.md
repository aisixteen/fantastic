# E306 · views_resume — views show what changed while the page could not hear of it

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E306: <check>`; its cells are made by the page's `create` in the case.

Scripted, no model, with a browser (`costs: free`). #1251: each web view draws from a view-model that reads its agent again when the page's socket comes back and when the server says it dropped events, and is made anew when its frame mounts again. This needs the whole product because the page's socket, the kernel's events, a PTY's output and the disk's changes meet a view's re-read only in a real page.

A terminal (an exec agent with a shell on a PTY), a folder view of the project and a file view of one file are made on the canvas. For each, four changes are made from outside the page: a line the shell prints, a file made in the folder, the file written again. The first is live. Then:

| check | what |
|---|---|
| 0 | the terminal, the tree and the preview are drawn |
| terminal r1, tree r1, preview r1 | a change made while the page's socket is down shows once the socket is back |
| terminal r2, tree r2, preview r2 | a change whose event the page never got shows once the page is told events were dropped |
| terminal r3, tree r3, preview r3 | a change made while the cell is closed (the canvas's `hide`) shows when the cell is shown again |
| agents list r1, r2 | an agent made on the canvas while the socket is down, and one made while the page is deaf to events, each get their row in the sidebar's list |
| 5 | no page error |

The agents list is no cell and its part of the sidebar stays mounted when hidden, so it has no r3. The store and the scheduler views have the same three checks in E155 and E156; the chat view in E302. The view-models' own rules are JS units (`src/tui/web/canvas/tests/`).
