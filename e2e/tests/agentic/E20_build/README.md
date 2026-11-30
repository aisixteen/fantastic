# `build` — it builds a program that actually runs

LIVE TEST 4 — plan, BUILD a program, and have it actually run.

    cargo run --manifest-path e2e/Cargo.toml --locked -- --id build

Harder than `live_plan.py` in the direction that matters: `live_plan` asked for a
CHANGE (a record edit the model could make with one verb). This asks for an
ARTIFACT — a durable program that totals a directory of readings and stores the
total — and then refuses to believe it exists until it has been watched doing its
job on input it has never seen.

Nothing about the API is given. The task names a CAPABILITY the way a person would.
A durable program here is a FILE the model writes plus a command that runs it: how
to stream a program's bytes to a file, which command executor may run it, how a
running program reaches another agent — all of it is in the kernel's own docs
(`reflect readme:'self-extension'`), and DISCOVERING that is half the task. Spelling
it out here would be dictation, and dictation is not emergence.

SCORING is three HARD checks, and the third is the one with teeth:

  1. AN ARTIFACT EXISTS — a program the model wrote and left in the store, and a
     command that actually ran it. Not "it said it built one".
  2. THE ANSWER IS RIGHT — the memory agent holds the true total. The numbers are
     minted with `secrets` at test time, so the total cannot be known, guessed, or
     recalled from training; a model that fabricates cannot land on it.
  3. THE CANARY — the harness writes a FOURTH file with a fresh random number and
     RE-RUNS the program (the same `start` command, against the file on disk). The
     stored total must become the NEW true total. This separates the two ways to
     satisfy (2): a model that read the three files in its own passes and wrote the
     sum itself passes (1) and (2) and FAILS HERE, and so does a program that
     hardcoded the number it happened to see.
     It asks for a PROGRAM, not a service. Nothing has to stay running between the
     model's pass and this one — an earlier revision demanded that, which was the
     harness inventing a requirement the task never stated and then grading against it.

SOFT — observed, never asserted: did a plan appear anywhere, how much planning
language showed up, and whether the last pass reported back in prose.

## Files

| file | what it is |
|---|---|
| `probe.rs` | the thin probe over `e2e/src/agentic/build.rs` (the fixture, the drive and the scoring, shared with `graph_shape`) |
| `kernel.yaml` | the agent roster this test builds, declared |
| `test.yaml` | limits and knobs; **backend-agnostic by construction** |
| `harness/E260_agentic_build` | the free scripted validation: a perfect actor (its own worker, and the operator's leg) passes the SAME scorer, a model that only says it built it and a hardcoded total fail |

Run it alone:

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id build
```

…or through the launcher, which picks the backend and the lanes:

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id build
```

The scripted validation costs no model passes:

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id agentic_build --only-free
```
