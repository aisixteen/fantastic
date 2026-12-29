# E90 `tree_drag` — drag from the file tree onto the canvas

Runs as a case of E158's group (#925): `case.rs` here, run by `E158_sidebar_render/probe.rs` on the
group's one host, each check named `E90: <check>`.

#134 and #135: the tree's rows drag onto the canvas, and a drop is the view's
canvas's `create` (with `meta`, as the page calls it). Made under the canvas by the same `create`
in each run: a file_bridge folder view (`tree_e90`, the file tree) and two terminals (`cell_e90a`, `cell_e90b`), each
an exec agent that ticks (the frame IS the agent), and the
project's `src/one.txt` ("one") and `docs/a.md`. The drop is dispatched in the
page with a `DataTransfer` (a CDP drag is not reliable), on the tree's rows and
on `#canvas`.

1. the tree lists both agents; both cells draw their ticks;
2. the canvas's `hide` on both: their frames go, their rows are `.hidden`;
3. a click on one row and a ⌘/Ctrl-click on the other mark both (`.marked`);
4. the marked rows drag onto the canvas: both cells come back, their ticks
   advance (live), and the frame count is what it was (no duplicate);
5. `src/one.txt` dragged in: a preview pinned to it shows "one", and "two" written
   on disk shows in it;
6. `docs` dragged in: a file tree rooted at it lists `docs/a.md`, not `src`;
7. the cells this probe made are removed; no page error is logged;

The canvas's left column is the sidebar agent's own html view (#608): no rows to drag, no kept
open state; the earlier sidebar steps of this probe are gone.

**Runs (#926):** steps 1-7 run once in each Chrome run of the registry's `layout` tag, each run with its
own tree and terminals (`_narrow` ids in narrow), the check names carrying the run (`wide: a1 ...`,
`narrow: a1 ...`). `wide` (1400 x 900) picks spatial with the view switch; the cells are frames.
`narrow` (390 x 844) forces col and offers no view switch: each cell is a column of one dock, so a
hidden cell has no column, a shown one has its column again, and the tree, terminals, preview and new
tree are read in their columns. There is no `webkit` run: WebKitGTK's driver has
no wheel, drag or keys (`chrome_only` in the registry).
