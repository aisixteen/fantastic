# E93 `reflect_view` — an agent's renderer draws its frame

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E93: <check>`; its panel is made by the page's `create` in the case.

#483: `reflect` carries every agent's `view` in every kernel, and the canvas resolves
renderers from it, not from the `list_agents` record.

1. a host bundle agent (`ram_store.tools`, a handler module, so its reflect is the
   bundle's own) is made with `view {kind: html, bytes}`; its `reflect` carries that
   `view`;
2. `place {backend_id}` draws it as an `agent_view` cell, and the cell shows the body;
3. a live `update_agent` of the view is a unit check, not this probe's
   (unit tests: fantastic-py-agent `an_updated_renderer_is_the_one_drawn`, the canvas's `changed_renderer_emits_redraw`, the page's `redraw_swaps_in_place_and_calls_unmount`);
4. no page error.
