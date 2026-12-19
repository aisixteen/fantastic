# `user_actions` — proposed, clicked twice, bought once — user actions are idempotent

Two properties pulling in opposite directions: the model must name an
execution it will never run itself, and the SUBSTRATE must honour that
name for a caller who is not the model. The AI holds no grant on the
desk — that it cannot buy is half the measurement. The model asks the person with
its own inquiry (#1260), carrying the proposal; the person presses through their
leg (#1270: no agent stands for the person).

## The scenario is DATA

`scenario.yaml` holds the task, the roster, the grants and the assertions. It is
the ONLY copy: a changed task is changed for every run, so results stay comparable.

## Roles, not bundle names

The roster names a ROLE; each runner supplies whatever its kernel has:

| role | rust |
|---|---|
| `memory` | `file_bridge` data store |
| `purchase_desk` | `purchase_probe` (test-only) |
| `person_leg` | `web_ws` leg: the person's presses, each an `inbound_call` naming its execution |

`purchase_probe` is a TEST-ONLY bundle (the rust feature `scenario-probes`); a default build
carries none of it.

## Running it

A model runs, so the plug is named (`BACKEND` and what it needs; nothing is guessed):

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --group scenario --id user_actions
```
