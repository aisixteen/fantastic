# E156 · scheduler_view — the canvas scheduler view over a real `scheduler.tools`

Scripted, no model, with a browser (`costs: free`). #507: the fantastic binary's own `scheduler.tools` (no stand-in), create, schedule, tick, unschedule.

A `scheduler.tools` agent `e156_sched` is seeded under the canvas (its frame draws the scheduler bundle's renderer), and a `ram_store.tools` target `e156_tgt` as its own child (it reaches the target by position: no grant fields). `list` goes through the cell's own page route.

| check | what |
|---|---|
| 0 | both agents are made (`list` answers); the view shows `nothing scheduled` |
| 5 | no page error |
