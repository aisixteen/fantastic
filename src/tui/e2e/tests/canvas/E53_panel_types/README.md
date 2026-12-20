# E53 `panel_types` (scripted)

One of each: an html panel (a py_agent renderer), a GL cell (a renderer drawing in the page's GL host), a terminal (its xterm on `.frame-body.xterm`, with `echo MARK-53` typed), a stream. Reloaded twice.

**PASS**: the same frame ids after each reload, the terminal replay still shows MARK-53, the html panel's text (in its shadow root) and the stream cell are there, and no page exception (WebGL off in headless is ignored).

Runs (#926), each check named by its run: **wide** (1400 x 900) as above, in both passes; **narrow** (390 x 844) forces col, which draws every cell as a leaf of the dock: the same leaves after each reload, the html panel's text in its leaf, and the terminal (made in the wide run: col leaves no free canvas to double-click) replaying MARK-53 in its leaf. Col is forced whatever is chosen, so only the spatial pass runs narrow. WebKitGTK is driven by E88.

**Group (#925)**: this folder hosts the panel kinds group, ONE launch (a debug build with the page hook; a fresh project whose `media/` the canvas's file leg serves, E54's clip made before the boot) for its cases, in order, every check named by its case: `E53` the free canvas pass, `E53_fit` the fit pass (its html panel the first agent, no other cell), `E54` [E54 media](../E54_media/README.md). The panels are made by the page's own `create`; between cases the reset deletes them, then every other child the last case left (the terminal the double click made); every page of a case closes with its origin's storage cleared, so each case sets its own view.
