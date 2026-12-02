# E42 `lay_out`

Every ported project is a spatial arrangement of panels. Six slides (py_agent panels) scattered; asked to put them in one row, in order, left to right.

**PASS** (the canvas's state, `web_call state`): slide 1..6 x strictly increasing, and all within one row height (dy ≤ 180). The AI moves a cell with `update_agent {id, meta: {x, y, w, h}}`, which the canvas reads (its docs).
