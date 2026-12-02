# E68 html_bundle

The html side of E67 (owner 2026-10-09: "all same with html agent — creation, edit, bundling"), driven the way a coding agent does it:

a) double-click → `python agent` places a panel (its starter renderer);
b) `update_agent {id, renderer: card.js}` sent through the host (a renderer drawing `HTML-E68-A`, written into its bundle folder) redraws it;
c) the canvas's `renderer` gives back what (b) set; the same body as `.fantastic/bundles/card_e68/` (`base: py_agent`, its renderer drawing the body), on disk before the page opens, is a tile in the popup's `host · bundles` group;
d) that tile places an instance showing `HTML-E68-A`;
e) the edited cell of (b) keeps its own body.

Run: `fantastic-e2e --id html_bundle`.
