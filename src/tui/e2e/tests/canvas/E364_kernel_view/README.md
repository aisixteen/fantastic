# E364 `kernel_view` — the view of the kernel's root

The root is no cell of a canvas and the agents list leaves its row out, so the case shows it as a panel does: a `py_agent` cell whose renderer mounts the root's own view (`ctx.page.mount`). A real Chrome opens the page (1400 x 900); the cell is 300 px wide, then 900.

Small cell:

1. the name, the work folder, the store, the agent that keeps the records and its folder, and the count of agents by kind are what the root's `reflect` answers; the whole count is the count of records on disk.

Then, without a reload:

2. an agent made on the sub-canvas, two levels under the root, is counted in its kind; deleted, it is not. The root tells of its own children only: this one is heard through the agent list (`tree_changed`);
3. another name and a description in the root's record (written while the host is stopped) show once the page's socket is back.

Large cell: 4. the same values, with nothing scrolled sideways (checked in the small cell too).

5. No error on the page, read before the host is stopped for 3.

The view has no control. The page's leg holds no line on the root in the shipped tree: this case adds `{call: [reflect, watch]}` on it to `web` and `canvas_ws` in its own tree.

Pictures (`core-<small|large>-<dark|day>.png`) are written beside the run's other files.
