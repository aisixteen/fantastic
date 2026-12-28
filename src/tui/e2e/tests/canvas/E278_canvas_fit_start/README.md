# E278 · canvas_fit_start — fit on a canvas with no cell (#905)

Runs as a case of E276's group (#925), its last: `case.rs` is run by `E276_canvas_layout/probe.rs` on the group's one launch, where `a` and `b` are seeded; its runs are the group's registry entry's (`E276_canvas_layout`, tag `layout`); each check name starts with `E278: `.

Free (`costs: free`, no model). Two chats (`a` and `b`, on a provider that is never asked, seeded as records) are cells of
`canvas_root`; the page opened is a second, empty canvas, so fit has no cell to show and nothing is picked. The agents
list is the kernel's, so it holds the chats.

**Runs (#926).** The probe runs once in each run its registry tag (`layout`) lists, at the viewport and through the
driver the registry's `runs:` map gives the run; every check name starts with the run (`wide: 1 …`).

* `wide` (Chrome, 1400 x 900): checks 1, 2 and 4.
* `narrow` (Chrome, portrait, under the 768 px breakpoint): col is forced and draws every cell, so no single frame is
  the first agent's: check 1 expects `col`, check 2 is that the list has its chat rows; then check 4.
* `webkit` (a WebKitGTK window through WebKitWebDriver, `fantastic_e2e::webdriver`, Linux only): checks 1 to 3, read
  through the debug page hook and the window's manifest (#927); the click is the window's own (the row hittable, then
  WebDriver's element click). WebDriver reads no page console, so check 4 is a note in `info`. On a machine with no
  WebKitGTK window (not Linux, no driver or display) the run is a note in `info` saying why.

**PASS** when every check of every run holds:

| check | what |
|---|---|
| 1 | the page starts in `fit` (`col` in the narrow run), and its canvas has no cell |
| 2 | fit shows the list's first chat agent row alone, never the kernel's root (narrow: the list has its chat rows) |
| 3 | webkit only: a click on another chat agent in the list shows that one (in Chrome the list's click is E277's check 4 on the same launch, and a pick that is no cell of the canvas is `canvas_state.test.js`, #923) |
| 4 | no page error |

Every wait is a state of the page, never a beat.
