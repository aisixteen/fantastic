# E156 · scheduler_view — the canvas scheduler view over a real `scheduler.tools`

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E156: <check>`; its scheduler is seeded at the group's launch.

Scripted, no model, with a browser (`costs: free`). #507: the fantastic binary's own `scheduler.tools` (no stand-in) is seeded and its renderer shows the empty schedule (`nothing scheduled`). This needs the whole product because the renderer's empty text needs a page.

A `scheduler.tools` agent `e156_sched` is seeded under the canvas (its frame draws the scheduler bundle's renderer).

| check | what |
|---|---|
| 0 | the cell is placed; the view shows `nothing scheduled` |
| r1 | #1251: a schedule added while the page's socket is down is listed once the socket is back |
| r2 | #1251: a schedule whose event the page never got is listed once the page is told events were dropped |
| r3 | #1251: a schedule added while the cell is closed is listed when the cell is shown again |
| c1 | team #447: Pause, pressed on a job's row, marks it `PAUSED`; the scheduler's `list` has it paused |
| c2 | team #447: Resume clears `PAUSED`; `list` has none paused |
| c3 | team #447: Delete asks `Delete this schedule?` in the row and removes nothing; Yes removes the job |
| 5 | no page error |

r1 to r3 start from a schedule added with the page listening (drawn live); every schedule is added from outside the page and runs once an hour, so none fires.

The `list` verb is a unit test of fantastic-scheduler.
