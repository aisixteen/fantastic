# E77 `update_reloads` — a frame's new renderer shows at once

Owner 2026-10-13: a coding agent changed a panel and it kept its old body until the
page was reloaded. On the thin client (canvas spec §1.5) a panel is an agent whose
bundle has a `renderer`; the change is `update_agent {id, renderer, can}` and the
canvas tells the page to `redraw` that frame.

1. two py_agent panels `t1` and `s1` (`Rig::panel`, each its own bundle folder), each
   drawing `MARK-v1`;
2. `renderer_v2.js` (draws `MARK-v2`) written into each bundle folder, then
   `update_agent {id, renderer: renderer_v2.js, can: {static_files: {call: [list]}}}`
   (the coding agent's call: the new renderer and a new line in one update);
3. each frame's shadow root shows `v2` within 5 s, with NO page reload; the record
   holds `renderer: renderer_v2.js`;
4. after a reload, still `v2`.
