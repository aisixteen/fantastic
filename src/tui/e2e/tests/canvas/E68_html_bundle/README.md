# E68 html_bundle

The html side of E67 (owner 2026-10-09: "all same with html agent — creation, edit, bundling"), driven the way a coding agent does it:

a) double-click → `python agent` places a panel (its starter renderer, program folder `programs/<id>/`);
b) (parked: a live update has no page route) `update_agent {id, renderer: card.js}` sent through the host (a renderer drawing `HTML-E68-A`, written into its program folder) redraws it;
c) the canvas's `renderer` gives back what (b) set.

Run: `fantastic-e2e --id html_bundle`.
