# E286 `view_group` — dock agents into tabs and splits (#1099)

**Group host (#925):** this folder's `probe.rs` runs the docks group on ONE launch (a debug build with
the page hook), the cases its `test.yaml` lists under `cases:`, in order, each its own pass or fail:
`E286` (`case.rs` here, below), `E287` (`../E287_column_dock`, the column view as a dock), `E69`
(`../E69_column`, the phone column against the desktop rects). Each case makes its cells by the page's
`create`; before each case every child of the main canvas the launch did not hold is deleted and the
browser's storage is cleared. Every check name starts with its case id (`E286: wide: a1 …`).

Three ticking terminals (`g_a`, `g_b`, `g_c`, made by the page's `create`) on a spatial canvas. Real mouse drags by the cell heads.

1. `g_b` dragged onto the centre of `g_a`: one dock with two tabs, both cells members, the group an agent on the canvas;
2. `g_c` dragged onto the right edge of the group: the dock holds a split with three leaves in all;
3. from the first tab, a click on the second selects it, and the terminal in it goes on ticking;
4. the first tab picked and the second right after it, ten times over with no wait (#1423): the second is shown at
   the end and held by the group, and no frame painted after a second pick shows the first again (the page notes the
   selected tab in each frame it paints);
5. `g_c` dragged out of the dock: it is a free cell again;
6. after a reload the dock is still there with its members;
7. the cells and the group are removed; no page error is logged.

The scripted ticker is the one of E90. No model.

**Runs (#926):** once in each Chrome run of the registry's `layout` tag, each run with its own three
terminals (`_narrow` ids in narrow), the check names carrying the run. `wide` (1400 x 900) is the above,
by the frames' heads. `narrow` (390 x 844) forces col: the cells are the columns of one dock, dragged by
their heads, and a drop edits the column tree the browser keeps (no group agent): 1. tabs inside the
column; 2. `g_c` dropped on the bottom edge goes under the tabs (the columns are one row already);
3. as above; 4. does not apply (no group answers a pick there); 5. does not apply (the column view has no free
canvas to drag a cell out onto; an info note says so); 6. the reload keeps the column's tabs; 7. as above. There is no `webkit` run:
WebKitGTK's driver has no wheel, drag or keys (`chrome_only` in the registry).
