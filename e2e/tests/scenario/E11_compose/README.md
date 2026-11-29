# `compose` — composed + computed + stored — the answer cannot come from weights

The answer CANNOT come from the model's weights: the digest is of a nonce
minted at test time, so the only way to produce it is to actually run code.
Fabrication is not merely detected here, it is impossible.

## The scenario is DATA

`scenario.yaml` holds the task, the roster, the grants and the assertions. It is
the ONLY copy: a changed task is changed for every run, so results stay comparable.

## Roles, not bundle names

The roster names a ROLE; each runner supplies whatever its kernel has:

| role | rust |
|---|---|
| `memory` | `file_bridge` data store |
| `compute` | `exec_bridge` |
| `render_sink` | `cli` bundle |

## Running it

A model runs, so the plug is named (`BACKEND` and what it needs; nothing is guessed):

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --group scenario --id compose
```
