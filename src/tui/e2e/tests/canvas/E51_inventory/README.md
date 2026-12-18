# E51 `inventory`

Inferred from a large canvas (about 30 cells: flows, PDFs, live iframes, GL). A synthetic 27-cell canvas of py_agent panels: 14 flow panels, 6 PDF panels, 4 service iframes (24 html) and 3 GL scenes (a renderer drawing in the page's GL host), plus the AI's own cell.

**PASS**: the counts are exact — by handler (24 html + 3 GL) or by role (14 flows · 6 docs · 4 services · 3 GL) —, in ≤ `max_page_calls` calls to the canvas and its cells in the host's log (no loop; every call the page's leg `canvas_ws` made aside, read off the host log's `by <caller>`).
