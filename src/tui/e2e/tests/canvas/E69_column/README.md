# E69 column

Runs as a case of E286's group (#925): `case.rs` here, played by `../E286_view_group/probe.rs` on its one launch (the last case); the panels are made by the page's `create`, and every check name starts `E69: `.

Owner 2026-10-11: the layout moves cells, never agents. Two panels are placed on the free canvas (the canvas's state); a 390px-wide tab (under 768px) draws the column view (#1099): one dock, a split row with each cell a column, in the canvas's order, none of them a free frame; a 1500px tab still draws the canvas rects; neither agent record carries geometry.

**Runs (#926):** one page per Chrome run of the registry's `layout` tag, the check names carrying the
run. `narrow` (390 x 844) is the phone tab: `narrow: mobile_layout_made`, `narrow: one_row_of_columns`
(the first cell's column left of the second's; the dock's ids in the canvas's order are a unit test,
`canvas_state.test.js`, #923), and `narrow: canvas_kept (the state, after the column view)` (the
canvas state still holds `a` at x 900). `wide` (1400 x 900) is the desktop tab: `wide: canvas_kept` (the
frame at the canvas rect). Each run ends with `<run>: cells_carry_no_geometry`. `webkit` (#926) is the
desktop tab in a WebKitGTK window (Linux): the free canvas picked on the view switch (the window opens in
the page's default view), then `webkit: canvas_kept`; a machine with no WebKitGTK window notes why.
