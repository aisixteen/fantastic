# E286 `view_group` — dock agents into tabs and splits (#1099)

Three ticking terminals (`g_a`, `g_b`, `g_c`) on a spatial canvas. Real mouse drags by the cell heads.

1. `g_b` dragged onto the centre of `g_a`: one dock with two tabs, both cells members, the group an agent on the canvas;
2. `g_c` dragged onto the right edge of the group: the dock holds a split with three leaves in all;
3. the second tab picked: its terminal's ticks advance (the stream stayed live);
4. `g_c` dragged out of the dock: it is a free cell again;
5. after a reload the dock is still there with its members;
6. the cells and the group are removed; no page error is logged.

The scripted ticker is the one of E90. No model.
