# E61 · canvas_cells — nothing floats; cells, peers, coding agents, page bundles

Runs as a case of E68's group (#925), last; its checks are named `E61: <check>` (`E61: wide: bare`).

Scripted, no model (`costs: free`). A FAKE `claude` first on PATH stands in for a
real coding agent (it prints a marker, then echoes what is typed).

**PASS** when every check holds:

| check | what |
|---|---|
| bare | a fresh canvas has no top bar, no floating bar, no cell (the sidebar is the page's left column beside the canvas, #904) |
| coding_seen | the double-click's popup lists the fake (the `programs` finder, through the login shell) |
| coding_listed | its tile is titled by its name alone, no path (owner 2026-10-09) |
| coding_clicked · coding_runs · coding_echoes | its tile starts it in a terminal cell; it prints its marker and echoes a typed line |
| coding_cell · coding_exact | the terminal's exec agent runs the full path (its job); it allows exactly that line |
| tree_cell · tree_lists_backend | a `file tree` cell from the double-click; the terminal's exec agent is a folder in it (its folders clicked open) |
| peer_opened · peer_empty · peer_own_records | `new_canvas` makes `canvas_second`, opened at `?canvas=canvas_second`: empty; its own record and state |
| peer_mounted | a page opened on the peer draws its canvas |
| bundle_runs | a py_agent bundle with a renderer runs the instance made on the peer |
| headless_canvas_refused | `--headless canvas` is refused and leaves the directory untouched (no page: once, with no run in its name) |

**Runs (#926):** every check but `headless_canvas_refused` runs once in each Chrome run of the registry's
`layout` tag, its name carrying the run (`wide: bare`, `narrow: bare`, ...). `wide` (1400 x 900) draws
each cell as a frame. `narrow` (390 x 844) forces col: no sidebar, each cell a column of one dock, so
`bare` also wants no column, the terminal, the tree and the card are read in their columns, and the
second double-click is on the strip above the columns. Each run makes its own peer
(`canvas_second`, `canvas_second_narrow`) and card, and deletes the cells it made on the main canvas
(the peer is one: a child of the main canvas, so a column of the next run's narrow page).
There is no `webkit` run: WebKitGTK's driver has no wheel, drag or keys (`chrome_only` in the registry).
