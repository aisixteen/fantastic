# E155 · store_view — the canvas store view over a real `append`

Scripted, no model, with a browser (`costs: free`). #505 (the view reads the `dump` shape the stores send: `tables.rows`) and #508 (an `append` emits `appended`, so the view refreshes by itself).

A `ram_store.tools` agent is seeded under the canvas (the canvas places it; its frame draws the store bundle's renderer in a shadow root). Then:

| check | what |
|---|---|
| 0 | the store's cell is placed; the view reads the empty store: `no rows yet` |
| 5 | no page error |

The `dump` shape (`tables.rows`) is a unit test of fantastic-ram-store.
