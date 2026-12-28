# E71 `full_return` — leaving an agent viewed full

Leaving an agent viewed full (Esc): the full agent goes, the view's background draws, THEN the
cells show — never a cell over a missing or old background.

It runs as a case of E87's group (#925): `case.rs`, called by `../E87_skins/probe.rs`.

Runs (#926), each check named by its run: **wide** is the measurement above; **narrow** forces
col, which has no full view; **webkit** is the free canvas in a WebKitGTK window (Linux), picked on
the view switch: a cell viewed full by its ⤢ and left by Esc, three rounds, with the window's own
pointer, click and key (`webkit: bg_set`, `webkit: cells_back`). The order of the frames on the way
back is read by a script Chrome adds to the page and stays wide's. A machine with no WebKitGTK
window notes why.
