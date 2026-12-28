# E68 html_bundle

The html side of E67 (owner 2026-10-09: "all same with html agent — creation, edit, bundling"), driven the way a coding agent does it:

a) double-click → `python agent` places a panel (its starter renderer, program folder `programs/<id>/`);
b) an edit (`update_agent {id, renderer}`) redrawing the panel, and the canvas giving the new
   renderer back, are unit checks (unit tests: fantastic-py-agent `an_updated_renderer_is_the_one_drawn`, the canvas's `changed_renderer_emits_redraw`, the page's `redraw_swaps_in_place_and_calls_unmount`).

**Group (#925):** this folder HOSTS the Popup group: `probe.rs` launches once (a debug CLI, the
fake `claude` first on PATH and a HOME with no profile, a bare canvas) and runs the cases its
`test.yaml` lists under `cases:`, in order:

| case | body | budget |
|---|---|---|
| E68 | `case.rs` (a) above) | 150 s |
| E61 | `../E61_canvas_cells/case.rs`: its card seed on the peer restarts the host | 20 s |
| E62 | `../E62_mcp_server/case.rs`, last: it stops and starts the host to write its key as records | 20 s |

Between cases the reset deletes the main canvas's children the last case placed (by the
children before and after it); E68 closes its page with the page's storage cleared, so E61
opens a fresh page. The cases that restart the host (E61, E62) are the last ones. Every check is named
`<case id>: <its name>` (`E68: created`).

Run: `fantastic-e2e --id html_bundle` (or `--id E68`, `--id E61`, `--id E62`: the whole group).
