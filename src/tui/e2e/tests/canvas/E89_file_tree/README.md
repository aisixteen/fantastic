# E89 `file_tree` — a live file tree and a read-only previewer

Runs as a case of E158's group (#925): `case.rs` here, run by `E158_sidebar_render/probe.rs` on the
group's one host, each check named `E89: <check>`.

#106: the project's folder as a tree (its agent rows are what its canvas reflects of
itself, `$parent`), and a read-only previewer that follows its selection or is pinned
to a path. Made at the case's start by the page's `create` (with `meta`; its line on `files`
is the one that create gives a file view): three file_bridge VIEW agents under the canvas
(`bridge: files`), each drawn by its renderer in its frame's shadow root: a folder
view of `.` (`tree_e89`), a file view pinned to `src/one.txt` (`prev_pin`) and a file
view the AI points elsewhere (`prev_follow`); a fourth, hidden until check s1, a file view of
`notes.md` (`prev_md`), and a hidden sentinel view; `src/one.txt` ("one"), `docs/a.md` and
`notes.md` written on disk. An AI-style
select is the AI's `update_agent {id: prev_follow, path}`.

1. the tree lists `src` and `docs`, never `.fantastic`;
2. a click on `src`'s triangle lists it;
3. `src/new.txt` written on disk appears in the open folder, no reload;
4. `src/one.txt` rewritten ("two") shows in the pinned preview's `.pv-code`;
5. `src/new.txt` removed: its row goes;
6. (an AI-style select has no page route: the file bundle's unit test
   `a_retargeted_view_lets_go_of_its_old_path_and_a_deleted_one_of_all` covers it);
7. the tree's agent rows are its canvas's reflect: `files` has its row with a badge;
9. (no editing: the canvas holds no `write`; 8 and 9 are gone)
   the filter field ("one.txt") narrows the loaded tree and hides `docs`;
   ↓ from it focuses the tree, an arrow key sets the cursor row; clearing it
   restores the tree;
   m1-m4 (#923, real presses on the rows): a click on `docs` then a Shift-click on
   `src/one.txt` marks `docs`, `src` and `src/one.txt` and the selection stays on `docs`; a
   ⌘-click (macOS) or Ctrl-click (elsewhere) on `src` unmarks it alone, the selection still on
   `docs`; a double-click on `docs` opens it (it lists `docs/a.md`, the bridge holds `docs`), a
   second one closes it (the bridge lets go of `docs`);
   collapsing `src` drops `src` from the bridge's holds (the same sentinel poll);
10. the three cells closed (the canvas's `hide`: the view agents stay): the bridge's holds (the
    `paths` of `unwatch_path` on a sentinel, polled up to 10 s) name none of
    `.`, `src`, `docs`, `src/one.txt`, `docs/a.md` except the paths of the file
    and folder views still on the canvas: a view keeps
    its own relay until it is deleted (#150), so its path is not a cell's leftover.
    s1-s3 (#923): a fourth view, a file view of `notes.md` kept hidden until now, is shown where
    the tree was: it draws the Markdown rendered with a Source chip; a press on the chip shows the
    file's source (`# Notes`), a second press the file rendered again; then it is hidden again.
    The previewer's pager (a file too large to read whole) is covered by its unit test only
    (`preview_vm.test.js`): a file view cannot list its folder, so the page never learns a
    file's size and never reaches the pager.
    p1-p3: two more file views kept hidden until now, `brief.pdf` (`prev_pdf`) and `dot.svg`
    (`prev_pic`): the first frames a PDF object holding the file's own bytes (about 300 KB, read in several pieces, #1521), the second paints the
    picture; both files rewritten on disk, each view draws the new one with no reload.
    p4-p7: a touchpad's pinch zooms what the view shows and leaves the page as it is. The picture by
    Chrome's own pinch: closed to half the size it opens at it stays in the middle of its pane, and opened
    again it is that size (p4a, #1399); zoomed, it fills the box the zoom gives it (p4b, #1398: its `object-fit` is `fill`); past the pane too: the pane scrolls, the spot under the pointer stays there,
    and a picture written over it is drawn at that zoom and that place. The PDF by the gesture events
    Safari sends, made by the test: its viewer is drawn twice as large, then half as large with the
    room to fill the pane (Chrome's viewer takes a pinch itself). Then both are hidden again.
12. the three views the probe placed (tree, pinned preview, follower) deleted by the canvas's
    `delete`, as the page deletes a cell (no restart), and their records gone from the disk: the
    bridge's holds name none of
    `.`, `src`, `docs`, `src/one.txt`, `docs/a.md` within 10 s except the path of a view still in
    the tree (the web host's own `static_files` of `.` keeps its relay), so check 10's exemption
    hides no leaked relay (the #157 test-design note, from #162).
11. no page error is logged (WebGL noise aside).
