# E287 `column_dock` — the column view drawn as a dock (#1099)

Two ticking terminals (`c_a`, `c_b`) with the canvas in col view.

1. the page draws one dock;
2. both cells are columns of it, side by side in the canvas's order, and no free frame is drawn;
3. `c_b` dragged onto the centre of `c_a`: tabs inside that column;
4. no page error is logged.
