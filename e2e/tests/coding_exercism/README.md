# coding_exercism — the emergent coder's PASS-RATE (a benchmark, not a lane)

Runs the whole coder loop over Aider's polyglot-benchmark (Exercism) exercises
— each a born-failing mini-repo with its OWN test suite as the objective
oracle. Zero kernel code: the E43 trio (file_bridge + a file_bridge `editor` +
exec_bridge runner) driven by the live model; scored by rerunning the
exercise's suite (+ never-touched-test check).

This is a BENCHMARK: heavy, paid, resumable — like `e2e/` emergence harness, it
is NOT in the launcher's groups. Run it directly: `fantastic-e2e gym` (the Rust runner
subcommand, `e2e/src/gym.rs`).

    cd e2e && set -a && . backends/connection.local.env && set +a
    cargo run --locked -- gym --lang python --limit 5          # cheap smoke
    cargo run --locked -- gym --lang python --only bowling
    cargo run --locked -- gym --lang all --jobs 4              # every language, 4 lanes
    cargo run --locked -- gym --pick python/wordy,rust/decimal # the exact work list
    cargo run --locked -- gym --langs python,go --skip-stored  # resume from runs/gym_results.jsonl

Flags: `--runtime` (`rust`), `--lang L|all`, `--langs a,b`, `--limit N`, `--sample N [--seed S]`
(a seeded subset), `--only NAME`, `--pick lang/ex,...`, `--jobs N`,
`--skip-stored`. `FANTASTIC_GYM_KEEP=1` keeps each exercise's workdir.

Backend from `e2e/backends/` (env), exactly like the e2e. The clone at
`tmp/repos/polyglot-benchmark` (fetched by the runner at the commit pinned in `src/fetch.rs` when a test finds it missing; no network = SKIP) stays pristine (per-exercise workdir, cleaned).
Prints a per-exercise table + a pass-rate per runtime.

Iter-1: python exercises, host (no container), 3 kernels (Python and Swift since removed). Roadmap: the
other languages, never JavaScript (its suites install npm packages) (→ container venue), a committed baseline to diff, per-model compare,
an E55 map-first arm. See tmp/exercism_gym.md.
