# E276 · canvas_layout — the page is `kernels | agents | canvas`

Free (`costs: free`, no model). A fresh canvas page: the sidebar's two lists draw beside the canvas,
each by its own renderer; each column has its own show/hide control; the canvas takes the width a
hidden column frees.

**PASS** when every check holds:

| check | what |
|---|---|
| 1 | the page draws `kernels` and `agents`, in that order, left of the canvas; both lists draw (a kernel row, an agent row) |
| 2 | the three boxes sit side by side and fill the page: `kernels \| agents \| canvas` with no gap |
| 3 | the kernels column hides on a click of its control (the agents column stays); the canvas takes exactly the width it frees; a click again gives it back |
| 4 | the same for the agents column |
| 5 | with both hidden the canvas is the page less the two control strips; both shown again, the first layout |
| 6 | the dark and the light skin: both lists still draw and each control's text is readable against the page (dark text on light, light on dark) |
| 7 | a tab narrower than 768px draws the canvas edge to edge: no sidebar |
| 8 | no page error |
