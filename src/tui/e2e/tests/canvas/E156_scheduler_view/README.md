# E156 · scheduler_view — the canvas scheduler view over a real `scheduler.tools`

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E156: <check>`; its scheduler is seeded at the group's launch.

Scripted, no model, with a browser (`costs: free`). #507: the fantastic binary's own `scheduler.tools` (no stand-in) is seeded and its renderer shows the empty schedule (`nothing scheduled`). This needs the whole product because the renderer's empty text needs a page.

A `scheduler.tools` agent `e156_sched` is seeded under the canvas (its frame draws the scheduler bundle's renderer).

| check | what |
|---|---|
| 0 | the cell is placed; the view shows `nothing scheduled` |
| 5 | no page error |

The `list` verb is a unit test of fantastic-scheduler.
