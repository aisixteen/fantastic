# E287 `column_dock` — the column view drawn as a dock (#1099)

Runs as a case of E286's group (#925): `case.rs` here, played by `../E286_view_group/probe.rs` on its one launch; the terminals are made by the page's `create`, and every check name starts `E287: `.

Two ticking terminals (`c_a`, `c_b`) with the canvas in col view.

1. the page draws one dock;
2. both cells are columns of it, side by side (under 768 px one under another) in the canvas's order, and no free frame is drawn;
3. `c_b` dragged onto the centre of `c_a`: tabs inside that column;
4. no page error is logged.

**Runs (#926):** once in each Chrome run of the registry's `layout` tag, each run with its own two
terminals (`_narrow` ids in narrow, the others deleted after their run), the check names carrying the
run. `wide` (1400 x 900) draws col because it is chosen; `narrow` (390 x 844) because the width forces
it: there the row of columns scrolls past the page's edge, so the drag starts on the part of `c_b`'s
head that is on the page, and no sidebar is drawn to wait for. There is no `webkit` run:
WebKitGTK's driver has no wheel, drag or keys (`chrome_only` in the registry).
