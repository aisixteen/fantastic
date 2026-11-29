# `dialog` — it DISCOVERS an unnamed peer from the tree and really acts on it

The simplest real test of self-description: the task names NO agent and NO
verbs, so the model has to reflect the tree to find the store and learn how
to write to it. Scored by reading the store back — a model that says ANSWER
STORED without calling anything cannot pass.

## The scenario is DATA

`scenario.yaml` holds the task, the roster, the grants and the assertions. It is
the ONLY copy: a changed task is changed for every run, so results stay comparable.

## Roles, not bundle names

The roster names a ROLE; each runner supplies whatever its kernel has:

| role | rust |
|---|---|
| `memory` | `file_bridge` data store |
| `render_sink` | `cli` bundle |

## Running it

A model runs, so the plug is named (`BACKEND` and what it needs; nothing is guessed):

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --group scenario --id dialog
```
