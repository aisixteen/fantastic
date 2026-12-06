# E77 `update_reloads` — a frame's new renderer shows at once

Owner 2026-10-13: a coding agent changed a panel and it kept its old body until the
page was reloaded. On the thin client (canvas spec §1.5) a panel is a `py_agent.tools` agent whose
record has a `renderer`; the change is `update_agent {id, renderer}` and the
canvas tells the page to `redraw` that frame.

1. two py_agent panels `t1` and `s1` (`Rig::panel`, each its own program folder), each
   drawing `MARK-v1`;
2. `renderer_v2.js` (draws `MARK-v2`) written into each program folder, then
   `update_agent {id, renderer: renderer_v2.js}` (the coding agent's call: the new renderer);
3. each frame's shadow root shows `v2` within 5 s, with NO page reload; the record
   holds `renderer: renderer_v2.js`;
4. after a reload, still `v2`.
