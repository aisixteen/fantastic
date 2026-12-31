# E360 `file_agent_view` — the view of a file agent

A `file_bridge` with no `view` is a file agent itself. Two are placed on the shipped canvas page: `docs`, which allows some paths of its folder, and `sealed`, which allows all of its folder and only reads. A real Chrome opens the page (1400 x 900); the cell of `docs` is 300 px wide, then 900.

Small cell:

1. the folder, the allowed paths, the access and the entries are what the agent's `reflect` and `list` answer; `sealed` says it only reads;
2. a click on a folder opens it in place with what `list` answers for it, a second click closes it; Enter on the folder's row does the same;
   2b. a folder of 201 files draws 200 of them, and the last one by a click on its button;
3. a click on a file opens the file on the canvas.

Then, without a reload:

4. a file made in the open folder shows, one deleted goes;
5. another `allow` in the record shows in the facts and in the entries.

Large cell: 6. the same values, with nothing cut or scrolled sideways (checked in the small cell too).

7. No error on the page.

The page's leg holds no line on the project's file agent in the shipped tree, so the page cannot tell where a file agent's folder is among its own files, and the files of a view are no buttons there. This case adds that line (`files: {call: [reflect, list]}`) to its own tree.

Pictures (`file-<small|large>-<dark|day>.png`) are written beside the run's other files.
