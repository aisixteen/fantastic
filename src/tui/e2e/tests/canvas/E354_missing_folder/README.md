# E354 · missing_folder — a file in a folder that is not there yet

Scripted, no model, with a browser (`costs: free`). One launch, one page, one cell on the main canvas: a file view pinned to `new/deep/file.txt`, whose folders are not on the disk.

This needs the whole product because the folders appear on a real disk, the file agent's watch moves down to them, and the change crosses the kernel and the page's socket to the preview.

| check | what |
|---|---|
| 1 | the preview says that its file is not there, and shows no text |
| 2 | #121: the folders and the file are made on the disk: the preview shows the text |
| 3 | #121: the file is written again: the preview shows the new text |
| 4 | the page was never loaded again, and it logged no error |

Run it alone: `fantastic-e2e --id missing_folder`.
