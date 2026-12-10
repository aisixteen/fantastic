# E155 · store_view — the canvas store view over an empty `ram_store.tools`

Scripted, no model, with a browser (`costs: free`). #505: a seeded store cell is placed, its renderer shows `no rows yet`, and the page has no errors. This needs the whole product because the renderer JS has no unit harness, so the empty-text render needs a page.

A `ram_store.tools` agent is seeded under the canvas (the canvas places it; its frame draws the store bundle's renderer in a shadow root). Then:

| check | what |
|---|---|
| 0 | the store's cell is placed; the view reads the empty store: `no rows yet` |
| 5 | no page error |

The `dump` shape (`tables.rows`) is a unit test of fantastic-ram-store.
