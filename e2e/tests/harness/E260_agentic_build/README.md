# `agentic_build` (E260) — the agentic fixtures, measured with NO model

`build` (E20), `graph_shape` (E32), `plan` (E21) and `docs_mechanics` (E22) are each a fixture, a
drive and a scorer (`e2e/src/agentic/{build,plan,docs}.rs`). Here a scripted OpenAI-compatible
server plays the model of an AI chat on the PACKAGED rust host and the same `play` a real model
runs through is scored. It replaces E20's former selftest (the fixture is passable by a perfect
actor; the canary fires) and is the model-less proof of the other three.

| case | what it proves |
|---|---|
| build own | the model writes the reference program through the file agent, builds its OWN `exec_bridge` worker and runs `main.py` there: all four checks hold, scored on THAT worker (the operator's idle leg does not win) |
| build leg | the same program run on the operator's `runner`: all four checks hold, scored on `runner` |
| build said-only | a model that only says it built it has no job: check 1 fails |
| build hardcoded | a program that stores the total it saw passes checks 1 and 2 and fails the CANARY (check 3): re-run after a fresh reading landed, the stored total does not follow |
| graph_shape | the `graph` arm's task carries the state-graph paragraph, the `bare` control's does not; the perfect actor passes both; an unknown arm is refused |
| plan | a `read_stream` line on `assets` alone: a browser is served `assets` and refused the other two; a line on all three fails, and so does a model that changes nothing |
| docs_mechanics | reflect the vault, open it with the code its docs teach, write the secret: pass; nothing written: fails the task; opened before its docs were read: fails check 2 |

What only a real model can show (all four tests are `costs: passes`): that a model FINDS the exec
runner and the `allowed` gate, writes a program that totals rather than a number, builds a
posture from three descriptions, and learns the vault's code from a reflect's `tier`/`verb`/`part`.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id agentic_build --no-model
```
