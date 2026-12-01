# E89 `file_tree` — a live file tree, a previewer and an editor

#106: the project's folder as a tree (every agent a folder in it), a previewer
that follows its selection or is pinned to a path, and an editor with a loud
conflict. Seeded: three file_bridge VIEW agents under the canvas (`bridge: files`,
placed with `meta`), each drawn by its renderer in its frame's shadow root: a folder
view of `.` (`tree_e89`), a file view pinned to `src/one.txt` (`prev_pin`) and a file
view the AI points elsewhere (`prev_follow`); `src/one.txt` ("one") and `docs/a.md` on
disk. An AI-style select is the AI's `update_agent {id: prev_follow, path}`; edit, save
and the conflict are the editor's own chip, keys and buttons.

1. the tree lists `src`, `docs` and `.fantastic` (highlighted);
2. a click on `src`'s triangle lists it;
3. `src/new.txt` written on disk appears in the open folder, no reload;
4. `src/one.txt` rewritten ("two") shows in the pinned preview's `.pv-code`;
5. `src/new.txt` removed: its row goes;
6. `update_agent {id: prev_follow, path: docs/a.md}` replies `updated`, the row is `.sel`, and the
   follower renders an `h1`;
7. the folder of agent `files` (found by its id, not its folder's
   name); the folder row has a badge; the follower shows its `agent.yaml`
   (containing `file_bridge`); the ⇄ chip shows the live agent (the host agent's
   own view: the reflect card naming `files`);
8. the pinned preview's Edit chip opens the editor; " three" typed; ⌘S (Ctrl-S off
   macOS) → the disk reads "two three"; `select` of the file shows it in the
   follower;
9. " four" typed (unsaved), the disk written "disk wins": `.pv-conflict` shows,
   the disk still reads "disk wins", a save by its keys is refused (the banner stays, the disk unchanged), and
   Reload puts "disk wins" in the editor and clears the banner;
   then " five" typed and the disk written "disk two": Compare shows `.pv-diff`
   and writes nothing; Keep mine writes "disk wins five" to the disk;
   the filter field ("one.txt") narrows the loaded tree and hides `.fantastic`;
   ↓ from it focuses the tree, an arrow key sets the cursor row; clearing it
   restores the tree;
   collapsing `src` drops `src` from the bridge's holds (the same sentinel poll);
10. the three cells closed (the canvas's `web_call hide`: the view agents stay): the bridge's holds (the
    `paths` of `unwatch_path` on a sentinel, polled up to 10 s) name none of
    `.`, `src`, `docs`, `src/one.txt`, `docs/a.md` except the paths of the file
    and folder views still on the canvas: a view keeps
    its own relay until it is deleted (#150), so its path is not a cell's leftover.
12. each exempted file or folder view deleted (the host's `delete_agent`): the
    bridge's holds name none of their paths within 10 s, so check 10's exemption
    hides no leaked relay (the #157 test-design note, from #162).
11. no page error is logged (WebGL noise aside).
