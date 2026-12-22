# S01 fit-start-click

## Problem

A page whose canvas has no cell drew nothing: fit had no agent to show, so the page was blank.
Now fit starts on the agents list's first chat, and a click on another chat in the list shows that one.

## Issue

#905 (the canvas view switch, fit by default); first checked by the probe `E278_canvas_fit_start`.

## Tested

- Kernel part: two chats `a` and `b` are made on `canvas_root` with the canvas's own `create` call (it makes
  exactly the record it is given, #1165: an `ai_chat.tools` record with no provider, a row and a cell only), and
  `new_canvas` makes `canvas_second`; each call answers the id it made, and `canvas_second`'s state has no cell.
- UI part: the page opens on `canvas_second` (1400x900, no remembered view) and shows the
  list's first chat; the UI step then clicks chat `b` in the agents list, and the page state shows fit chosen and drawn with the one frame `b`.

## Negative control

Wrong values that must fail:
- `expect.page.frames: [a]` fails the UI part with `S01 UI: the page state: $.frames: want ["a"], got ["b"]`,
  and the line that says the kernel part passed and the input path is broken.
- `expect.state.canvas_second.cells: [a]` fails the kernel part with
  `S01 kernel: the state of canvas_second: $.cells: want ["a"], got []`.

Proof: `scenarios::tests::s01_fails_on_its_negative_controls` holds both wrong values against the states
S01 must produce and checks those failure lines. On a live page: with the agents list's own first
pick taken out, the page was blank and the UI step failed with `the page shows the first chat ["a"]
before the click`; as shipped it passes.
