# E276 · canvas_layout — the page is `kernels | agents | canvas`

Free (`costs: free`, no model). A fresh canvas page: the sidebar's two lists draw beside the canvas,
each by its own renderer; each column has its own show/hide control; the canvas takes the width a
hidden column frees.

It runs once in each Chrome run its registry tag (`layout`) lists (#926); each check name starts
with its run (`wide: 3 …`). The WebKitGTK run is driven by its own probe (E88): an info note says so.

**PASS** when every check holds:

| run | check | what |
|---|---|---|
| wide | 1 | the page draws `kernels` and `agents`, in that order, left of the canvas; both lists draw (a kernel row, an agent row) |
| wide | 2 | the three boxes sit side by side and fill the page: `kernels \| agents \| canvas` with no gap |
| wide | 3 | the kernels column hides on a click of its control (the agents column stays); the canvas takes exactly the width it frees; a click again gives it back |
| wide | 4 | the same for the agents column |
| wide | 5 | with both hidden the canvas is the page less the two control strips; both shown again, the first layout |
| wide | 6 | the dark and the light skin: both lists still draw and each control's text is readable against the page (dark text on light, light on dark) |
| wide | 9a-9e | the agents list scrolls, and keeps its scroll position and the row in view when an agent above it is deleted and one is made below it |
| wide | 10a | a kernel that dials in (a `hello {guid, leg}` on the host's ws face, as a `ws_bridge` leg says it) is a row of the kernels list |
| wide | 10b | a click on its row says `select_kernel {guid}` on the page bus (#923), heard on the bus's cross-tab channel as the canvas's other tabs hear it; nothing on the page acts on it yet (a switch waits for the peer lines, #763) |
| narrow | 7 | a tab narrower than 768px draws the canvas edge to edge (the tab's own width, read from the page's state: a browser window may not go as narrow as the registry asks): no sidebar |
| each | 8 | no page error |

In the narrow run checks 1-6, 9 and 10 do not apply: under 768px the page draws no sidebar
(`sideHidden`, `canvas_state.js`), so there is no column, no show/hide control and no kernel row;
an info note says so.
