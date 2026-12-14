# E78 `fit` — a panel sizes its frame to its content

The thin-client spec has no `fit` verb; this twin follows open point O5's default: the
renderer context has `ctx.fit({max_width?})` (page JS: measures the body, sends the
canvas `move` with the new w/h, resolves `{width, height, overflowed}`).

Three py_agent panels (`Rig::panel`): `sb` and `tb` draw a 640×360 box, `tx` a long
paragraph; each body has 8 px padding. Each panel's verb `fit` emits `{type: fit}` to
its renderer, which calls `ctx.fit` and reports the result through its own verbs
(`fitted`), kept for its verb `last`. The probe asks as the page does: the panel's
verbs `fit` and `last` as the page calls them.

1. `sb`, `tb`: fitted to 656×376 (the box plus the padding), not overflowed; the
   frame on the page is that size; `tb`'s frame body no longer overflows;
2. `tx` with `max_width: 400`: 400 wide, taller than 120, no overflow;
3. a `fit` to an agent that does not exist is refused `not_found`;
4. the canvas state (`state`) holds the fitted widths.
