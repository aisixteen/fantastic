# E53 `panel_types` (scripted)

One of each: an html panel (a py_agent renderer), a GL cell (a renderer drawing in the page's GL host), a terminal (its xterm on `.frame-body.xterm`, with `echo MARK-53` typed), a stream. Reloaded twice.

**PASS**: the same frame ids after each reload, the terminal replay still shows MARK-53, the html panel's text (in its shadow root) and the stream cell are there, and no page exception (WebGL off in headless is ignored).

Runs (#926), each check named by its run: **wide** (1400 x 900) as above, in both passes; **narrow** (390 x 844) forces col, which draws every cell as a leaf of the dock: the same leaves after each reload, the html panel's text in its leaf, and the terminal (made in the wide run: col leaves no free canvas to double-click) replaying MARK-53 in its leaf. Col is forced whatever is chosen, so only the spatial pass runs narrow. WebKitGTK is driven by E88.
