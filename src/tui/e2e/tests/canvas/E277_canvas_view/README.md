# E277 · canvas_view — the view switch `fit | col | spatial` (#905)

Runs as a case of E276's group (#925): `case.rs` is run by `E276_canvas_layout/probe.rs` on the group's one launch, where `a` and `b` are seeded; its runs are the group's registry entry's (`E276_canvas_layout`, tag `layout`); each check name starts with `E277: `.

Free (`costs: free`, no model). Two chat agents (`a`, `b`, on a provider that is never asked, seeded as records) are cells of the canvas; the
page starts with no remembered choice (the page's own default).

It runs once in each run its registry tag (`layout`) lists (#926); each check name starts
with its run (`wide: 1 …`). The `webkit` run opens the page in a WebKitGTK window (Linux; a machine with
no WebKitGTK window notes why in `info`): checks 1 and 2, the press being the window's own click and the
mode read through the debug page hook; WebDriver reads no page console, so 9 is a note there.

**PASS** when every check holds:

| run | check | what |
|---|---|---|
| wide | 1 | the page starts in `fit`; a press on the switch moves it to `col` (the pressed button and the canvas's `data-view` follow) |
| wide | 2 | a reload keeps the choice (`spatial`) |
| wide | 4 | fit: a click on `b` in the agents list shows `b` alone, filling the pane (less the switch's strip) |
| wide | 5 | fit: hiding the kernels column then the agents column refits the agent to the wider pane; showing them again gives it back |
| wide | 8 | the light and the dark skin: the fit agent draws and the switch's text is readable against the page |
| narrow | 7 | a tab narrower than 768px is forced to `col`, with no switch (the page's state says `col` is drawn; the choice it keeps is noted) |
| webkit | 1 | as wide's 1, in the WebKitGTK window |
| webkit | 2 | as wide's 2, in the WebKitGTK window |
| each | 9 | no page error |

In the narrow run checks 1, 2, 4, 5 and 8 do not apply: under 768px col is forced and the switch
hidden, and no sidebar is drawn (`sideHidden`, `canvas_state.js`), so there is no switch to press,
no agents list row and no column to hide; an info note says so.

Every wait is an event of the page (a DOM state), never a beat.

One wiring check per control (#923): the mode pairs and which choice a reload keeps are unit tests
(`src/tui/web/canvas/tests/canvas_state.test.js`, `canvas_vm.test.js`, `view_mode.test.js`); the
`spatial` button is pressed in check 2 and the `fit` button in check 8.
