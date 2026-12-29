# E142 · bounded_stop — a signal stop is bounded

Scripted, no model (`costs: free`). #562: a bounded stop. A stub model answers its first call after 10 s and never answers later ones, so a model call is in flight at every stop. No page is open and none is flushed (the thin client has no page kernel): the stop bound is the kernel's alone.

1. First boot makes the store from the blueprint, then stops; the root's AI (a chat `ai` and its provider `ai_provider`) and the chat `c562` with its provider are written as records, every line in its own record. `fantastic send` speaks as the `mcp` leg, which holds no line on the provider: the probe writes `ai_provider: {call: [complete]}` into the records of `mcp` and its parent `web` (a line is capped by the parent's).
2. (a) `SIGTERM` with the 10 s pass in flight: the stop waits for the pass, which finishes (it is not cancelled: it ends before the 15 s quiesce limit, #1153), inside the 120 s grace.
3. (b) `SIGTERM`; once a `send` is refused as draining (the stop has begun), `SIGTERM` again: the second hurries the stop (#1153): the call in flight is cancelled and settled, the rows are still flushed, and it exits 0.

How a call ended, and when, is read from the kernel's record (`kernel_memory.db`), not from how long the stop took: after the calls ended the stop closes its stores, and their disk syncs take what the disk needs.

**PASS** when every check holds:

| check | what |
|---|---|
| a0 | the lock and the web record's port exist while it runs |
| a1 | the model call is in flight (a POST reached the stub) |
| a2 | a clean stop exits 0 |
| a3 | it waited for the pass (>= 6 s) |
| a3b | the pass was not cancelled: the kernel's record says `completed` |
| a4 | under the grace (< 120 s) |
| a5 | the lock is released |
| a6 | the lock names the host no more |
| b0 | the model call is in flight again |
| b0b | the first signal is taken: a `send` is refused as draining |
| b1 | a second signal hurries the stop, which exits 0 |
| b2 | the call in flight is not waited for: the kernel's record says `cancelled`, < 10 s after it |
| b3 | the lock is released |
| b4 | the lock names the host no more |
