# `deadletter` — a flaky call is retried by the kernel and mourned by the ledger

Whether the model lets the KERNEL retry — one send carrying a `retries`
budget — rather than re-sending by hand. Re-sending by hand produces the
right answer for the pump and no dead-letter row for the valve, which is
exactly the state a caller cannot reason about later.

## The scenario is DATA

`scenario.yaml` holds the task, the roster, the grants and the assertions. It is
the ONLY copy: a changed task is changed for every run, so results stay comparable.

## The roster

Each entry names its bundle and its agent id:

| bundle | what it is |
|---|---|
| `file_bridge.tools` | the data store |
| `plant_probe.tools` | test-only |

`plant_probe` is a TEST-ONLY bundle (the rust feature `scenario-probes`); a default build
carries none of it.

## Running it

A model runs, so the plug is named (`BACKEND` and what it needs; nothing is guessed):

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --group scenario --id deadletter
```
