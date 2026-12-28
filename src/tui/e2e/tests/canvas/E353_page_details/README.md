# E353 · page_details — small promises of the canvas page that only a real page can break

A group of its own (#925): one launch, one stub model, one page per case. Its checks are named `<case>: <check>`. #351: each of these had units only, and each needs the whole product, because what it reads is what a browser drew after the page was opened, an event came from the kernel, or a file was asked for by a link.

Scripted (a stub vLLM model, no key), with a browser (`costs: free`).

| case | check | what |
|---|---|---|
| `E353_newest` (#217) | 1 | a chat whose rows fill at least three pages of its history opens with its newest message last, the view at its end, with nobody scrolling |
| | 2 | the rows of the older pages are drawn above, out of the view |

The old rows are messages sent to the chat before any page is open, until the history the view reads comes in three pages. What new rows do to a view that is open is E157's (`12c` and the scroll checks after it). The order in which the pages are put together is a JS unit too (`src/tui/web/canvas/tests/`).
