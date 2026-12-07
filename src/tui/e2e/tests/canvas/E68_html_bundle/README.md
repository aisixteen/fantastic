# E68 html_bundle

The html side of E67 (owner 2026-10-09: "all same with html agent — creation, edit, bundling"), driven the way a coding agent does it:

a) double-click → `python agent` places a panel (its starter renderer, program folder `programs/<id>/`);
b) an edit (`update_agent {id, renderer}`) redrawing the panel, and the canvas giving the new
   renderer back, are unit checks (unit tests: fantastic-py-agent `an_updated_renderer_is_the_one_drawn`, the canvas's `changed_renderer_emits_redraw`, the page's `redraw_swaps_in_place_and_calls_unmount`).

Run: `fantastic-e2e --id html_bundle`.
