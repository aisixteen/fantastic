# E155 · store_view — the canvas store view over a real `append`

Scripted, no model, with a browser (`costs: free`). #505 (the view reads the `dump` shape the stores send: `tables.rows`) and #508 (an `append` emits `appended`, so the view refreshes by itself).

A `ram_store.tools` agent is seeded under the canvas (the canvas places it; its frame draws the store bundle's renderer in a shadow root). `dump` goes through the cell's own page route. Then:

| check | what |
|---|---|
| 0 | the store and its cell exist; the view reads the empty store: `no rows yet` |
| 2 | `dump` answers `tables.rows` (empty here) |
| 5 | no page error |
