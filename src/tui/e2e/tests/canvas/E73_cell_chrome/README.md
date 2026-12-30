# E73 `cell_chrome` — a cell's border, corners and hover cost

Owner 2026-10-11: a cell's chrome must show on its REAL border — with the pointer a little above or beside the cell, not only over its content — and it resizes from every corner. The hover must cost nothing measurable.

Six file view agents are placed on `canvas_root`; the background is an animated shader picked on the background agent (`plasma-waves`).

1. pointer away → the controls in its head hidden; 10px above the cell / 10px right of it → they show;
2. each corner handle (nw, ne, sw, se) dragged → the size changes and the OPPOSITE corner stays put;
3. six cells over an animated background: frame rate and the GPU process's CPU with the pointer at rest vs sweeping over the cells.
4. ▁ minimizes c1 to its bar and back; ⤢ views it full and back;
5. every head control, pressed through the driver and read back from the canvas's `state` or the agent's record (#923): 🔒 on c0 locks, then unlocks (`delete_lock`); ⟳ asks the kernel for c0's renderer again (the kernel root's `renderer` rows in the host's log) and it draws again; × hides c0 (`hidden`, its record kept); Shift+× deletes c1 (gone from the canvas and from disk); a double click on c3's head minimizes it and back (`min`); a drag of its head moves it (its `x`/`y` in the record, its size kept); the head's menu hides c3 and deletes c4.

Runs (#926), each check named by its run: **wide** (1400 x 900) is all of the above; **narrow** (390 x 844) forces col, which draws every shown cell as a leaf of the dock and no frame, so there is no chrome, corner or head control to press: its one check is that the leaves are the canvas's shown cells. **webkit** is the free canvas in a WebKitGTK window (Linux), picked on the view switch: ▁ and ⤢ on `c2`, then 🔒, ⟳ and × on `c5`, pressed with the window's own pointer and click and read back as wide reads them (`min_button_minimizes`, `max_button_views_full`, `max_button_goes_back`, `lock_button_locks_and_unlocks`, `reload_button_asks_the_renderer_again`, `close_hides_the_cell_and_the_agent_stays`). The chrome at a point beside a cell, the corners, the hover's cost, Shift+×, the head's double click, drag and menu are made by Chrome's input and stay wide's. A machine with no WebKitGTK window notes why.

It runs as a case of E87's group (#925): `case.rs`, called by `../E87_skins/probe.rs`.
