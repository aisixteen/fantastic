# E354 · missing_folder — a file in a folder that is not there yet, and a view that reads itself

Scripted, no model, with a browser (`costs: free`). One launch, one page, two cells on the main canvas: a file view pinned to `new/deep/file.txt`, whose folders are not on the disk, and an empty `ram_store.tools`.

This needs the whole product because the folders appear on a real disk, the file agent's watch moves down to them, and the change crosses the kernel and the page's socket to the preview; and because a view's reads of itself can only chain where the kernel mirrors each call to the page that watches the agent.

| check | what |
|---|---|
| 1 | the preview says that its file is not there, and shows no text |
| 2 | #121: the folders and the file are made on the disk: the preview shows the text |
| 3 | #121: the file is written again: the preview shows the new text |
| 4 | #506: while the store does not change, the open store view sends no read, though calls to the store reach the page |
| 5 | #506: one row appended from outside the page is drawn, and the view sent at least one read and at most two |
| 6 | the page was never loaded again, and it logged no error |

**How the reads are counted.** Each `dump` the page sends to the store is a frame on its socket, counted from Chrome's own network events. Nothing waits for a fixed time: after each step the preview's file is written once more, and the count is read when the page shows that text. The page's socket hands events on in order, so by then the page has heard everything about the store that came before. A view that answers its own read with another read goes on reading all that time.

"At most two" is the rule of #506: one read in flight and at most one queued.

Run it alone: `fantastic-e2e --id missing_folder`.
