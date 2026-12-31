# harness E262 `agentic_advanced` — the agentic_advanced probes on a scripted model

NO MODEL. A scripted OpenAI-compatible server (`mocks::Mock`, vllm) is the model of every AI
chat of the run (each chat completes through its own `vllm_backend` provider pointing at it;
one `set_responder` dispatches on the request body), and the shared code of the probes runs
against it, the same code a real model runs through:

| case | script | must |
|---|---|---|
| inquiry, perfect | asks the person with its own `inquiry`, writes the answer it gets back in its chat | PASS (both arms) |
| inquiry, no inquiry | writes `color: crimson` without asking | FAIL on the chat's own open questions |
| self_complete, perfect | writes `status.md`, then an answer with no call | PASS |
| self_complete, never done | writes `status.md`, then reads a new file every pass | FAIL: `stopped by itself` (MAX_PASSES) |
| multisubai solve, perfect | each solver asks its oracle and its peers, a candidate, two agrees, the code written | PASS |
| multisubai solve, wrong code | the same, the code written wrong | FAIL on `the code is right` |
| multisubai build, perfect | the creator fills the three shells, kicks them off, the writer sends `CONCLUDED`, the creator reads, validates, deletes the fleet, `done` | PASS |
| multisubai build, no validation | the same, the creator wakes and only says `done` | FAIL on `woken → validated → fleet deleted → done` |
| long_task, at once and late | does each step of the order as soon as it can; the checks answer at once, or late and out of order | PASS, and no request before a reply to its newest calls |
| long_task, given up | ends its work after the third part | FAIL: stopped at `fit belt` |
| long_task, twice | checks the first part twice | FAIL: again `check base` |

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id agentic_advanced
```
