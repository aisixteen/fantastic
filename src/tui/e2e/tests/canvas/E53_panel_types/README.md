# E53 `panel_types` (scripted)

One of each: an html panel (a py_agent renderer), a GL cell (a renderer drawing in the page's GL host), a terminal (its xterm on `.frame-body.xterm`, with `echo MARK-53` typed), a stream. Reloaded twice.

**PASS**: the same frame ids after each reload, the terminal replay still shows MARK-53, the html panel's text (in its shadow root) and the stream cell are there, and no page exception (WebGL off in headless is ignored).
