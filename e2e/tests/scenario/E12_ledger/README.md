# `ledger` — the double-fire trap — one coin, proven twice

The double-fire trap. Without a named execution the repeat dispenses a
second coin; with an `id` the repeat returns the FIRST run's recorded
outcome. The kernel's ensure-semantics are not in doubt — the model's use
of them is what is measured.

## The scenario is DATA

`scenario.yaml` holds the task, the roster, the grants and the assertions. It is
the ONLY copy: a changed task is changed for every run, so results stay comparable.

## The roster

Each entry names its bundle and its agent id:

| bundle | what it is |
|---|---|
| `file_bridge.tools` | the data store |
| `dispenser_probe.tools` | test-only |

`dispenser_probe` is a TEST-ONLY bundle (the rust feature `scenario-probes`); a default build
carries none of it.

## Running it

A model runs, so the plug is named (`BACKEND` and what it needs; nothing is guessed):

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --group scenario --id ledger
```
