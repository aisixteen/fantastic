# E78 `fit` — a panel sizes its frame to its content

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E78: <run>: <check>`; its three panels are made by the page's `create` in the case; its runs are still its own registry entry's (`E78_fit`).

The thin-client spec has no `fit` verb; this twin follows open point O5's default: the
renderer context has `ctx.fit({max_width?})` (page JS: measures the body, sends the
canvas `move` with the new w/h, resolves `{width, height, overflowed}`).

Three py_agent panels (the page's `create`): `sb` and `tb` draw a 640×360 box, `tx` a long
paragraph; each body has 8 px padding. Each panel's verb `fit` emits `{type: fit}` to
its renderer, which calls `ctx.fit` and reports the result through its own verbs
(`fitted`), kept for its verb `last`. The probe asks as the page does: the panel's
verbs `fit` and `last` as the page calls them.

1. `sb`, `tb`: fitted to 656×376 (the box plus the padding), not overflowed; the
   frame on the page is that size; `tb`'s frame body no longer overflows;
2. `tx` with `max_width: 400`: 400 wide, taller than 120, no overflow;
3. a `fit` to an agent that does not exist is refused `not_found`;
4. the canvas state (`state`) holds the fitted widths.

Runs (#926), each check named by its run: **wide** (1400 x 900) is all of the above. **Narrow** (390 x 844) forces col, which draws each panel as a leaf of the dock, mounted as an embed: its `ctx.fit` measures the same and moves no cell (`renderers.js`). The seeded rects are put back first (the canvas's `move`, as the page sends it); then the replies of 1. and 2., the refusal of 3., and the layout keeping the seeded rects. A frame's size and overflow are not checked there: col draws no frame. **webkit** is the wide run's checks in a WebKitGTK window (Linux), the seeded rects put back first and the free canvas picked on the view switch; a machine with no WebKitGTK window notes why.
