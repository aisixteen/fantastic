# E276 · canvas_layout — the page is `kernels | agents | canvas`

**The layout group's host (#925).** This folder's `probe.rs` runs the cases its `test.yaml` lists under
`cases:` on ONE launch, in order, each its own pass or fail:

| case | folder | what |
|---|---|---|
| E276 | `E276_canvas_layout` (`case.rs`) | the page is `kernels \| agents \| canvas` (#904), below |
| E277 | `E277_canvas_view` (`case.rs`) | the view switch `fit \| col \| spatial` (#905) |
| E278 | `E278_canvas_fit_start` (`case.rs`) | fit on a canvas with no cell (#905), last (its peer canvas is made by its call) |

Every check keeps its member's name, prefixed with the case id (`E276: wide: 3 …`); each case's budget is its old
`limits.seconds` (180, 120, 150 s). `--id E277` runs the whole group.

* **Launch:** a debug CLI (the page hook, #922), the page's own default view (fit), and every chat a case needs
  seeded as records, each on a provider that is never asked: E276's `c00`..`c29` and `a`, `b` (E277's and E278's).
* **Reset before each case, calls only:** the canvases the last case's calls made are deleted (E278's
  `canvas_second`), then every child of `canvas_root` the case does not start with (what a case made, as E276's
  `c99`, and E276's seeded chats once E276 has run, so `a` is the first chat again); after a case has run, a page
  is opened and its origin's localStorage cleared as it closes (the view a case chose); the skin agent's `skin` is
  put back as the launch had it (E276 and E277 pick day, then dark). The host is never restarted.

Free (`costs: free`, no model). A fresh canvas page (the group's launch also seeds `a` and `b`, two more rows): the sidebar's two lists draw beside the canvas,
each by its own renderer; each column has its own show/hide control; the canvas takes the whole width
of a hidden column, whose control stands in the title row of the other one (#1366).

It runs once in each Chrome run its registry tag (`layout`) lists (#926); each check name starts
with its run (`wide: 3 …`). The `webkit` run opens the page in a WebKitGTK window (Linux; a machine with none notes why in `info`) and holds checks 1-6 and 10 there, by the same driver: its reads, the window's own clicks. Check 9 needs a wheel (Chrome's input) and stays the wide run's; WebDriver reads no page console, so 8 is not judged there.

**PASS** when every check holds:

| run | check | what |
|---|---|---|
| wide | 1 | the page draws `kernels` and `agents`, in that order, left of the canvas; both lists draw (a kernel row, an agent row) |
| wide | 2 | the three boxes sit side by side and fill the page: `kernels \| agents \| canvas` with no gap |
| wide | 3 | the kernels column hides on a click of its control (the agents column stays as wide); the canvas takes exactly the width it had, so no empty strip is left; its control, `Show kernels`, stands small at the left of the agents' title row; a click on it gives the column back |
| wide | 4 | the same for the agents column, its control at the left of the kernels' title row |
| wide | 5 | with both hidden the canvas is the page less one 28 px strip that holds the two controls, one under the other; both shown again, the first layout |
| wide | 6 | the dark and the light skin: both lists still draw and each control's text is readable against the page (dark text on light, light on dark) |
| wide | 9a-9e | the agents list scrolls, and keeps its scroll position and the row in view when an agent above it is deleted and one is made below it |
| wide | 10a | a kernel that dials in (a `hello {guid, leg}` on the host's ws face, as a `ws_bridge` leg says it) is a row of the kernels list |
| wide | 10b | a click on its row says `select_kernel {guid}` on the page bus (#923), heard on the bus's cross-tab channel as the canvas's other tabs hear it; nothing on the page acts on it yet (a switch waits for the peer lines, #763) |
| narrow | 7 | a tab narrower than 768px draws the canvas edge to edge (the tab's own width, read from the page's state: a browser window may not go as narrow as the registry asks): no sidebar |
| narrow | 7b | #1288: its `lists` button (a real click) opens the sidebar over the column, its kernels and agents lists drawn and the canvas still edge to edge; a second click closes it |
| narrow | 7c | #1288: with the lists open, a real click on a guest's row (the chat `g276`, made on the garage sub-canvas: no cell of this canvas) opens it as the column, edge to edge, its view drawn, and the lists close |
| each | 8 | no page error |

In the narrow run checks 1-6, 9 and 10 do not apply: under 768px the page draws no sidebar beside
the canvas (`sideHidden`, `canvas_state.js`), so there is no column to collapse and no kernel row to
press; 7b opens it over the column. An info note says so.
