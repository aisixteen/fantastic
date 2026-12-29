# The Rust e2e harness (#779)

## Shape

- `e2e/` is ONE cargo crate, `fantastic-e2e`:
  - the lib `fantastic_e2e` (`src/`) holds the helpers;
  - the one binary `fantastic-e2e` is the launcher, with every probe compiled in.
- A test is a folder: `test.yaml` (what to measure, how long) and `probe.rs`.
  - `test.yaml` declares `runner: probe.rs`.
  - `probe.rs` exports `pub const PROBE: Probe`.
- `build.rs` registers every `<root>/<group>/<id>/probe.rs` by its directory, for the
  roots `e2e/tests`, `src/tui/e2e/tests` and `kiosk/e2e/tests`. Adding a test is still adding a directory.
- A group test (one launch, `group::run`, #925) is a HOST folder whose `test.yaml` lists its cases under `cases:`.
  Each other case keeps its own folder `<case>_<name>/` with a `case.rs` (no `test.yaml`, no `probe.rs`), which
  the host's `probe.rs` includes with `#[path]`. A member folder stays a UI test for `ui_registry.yaml`, its
  `case.rs` is read by the markup scans, and a change under it reruns its host (`--rerun-changed`).

## Another repo's harness (#848)

A product over base's kernel runs its suite with this lib, copying nothing:

- its `build.rs` (`fantastic-e2e` as a build-dependency) calls
  `fantastic_e2e::probe_registry::write(&repo, &["e2e/tests"])`, and its `main.rs`
  `include!`s `$OUT_DIR/probes.rs` as base's does;
- its `main` first calls `fantastic_e2e::init(Harness::product(repo, e2e_dir, test_roots,
  Kernel::Product { build, bin }))`, then `fantastic_e2e::runner::entry(&argv, PROBES)`;
- `entry` also serves `probe <test dir>` (the subcommand the launcher spawns), so the binary's `main` is `init` + `entry` and nothing else;
- the build-dependency compiles the whole `fantastic-e2e` lib once more for the build
  script (a release build's `build-override` profile differs, so it is not shared) —
  the accepted cost of the generator living in the lib; `probe_registry.rs` itself is
  std-only;
- the launcher runs `build` in the repo ONCE per run (when an unmuted picked test is a
  runtime cell, i.e. spawns a kernel), and every probe's
  `host::ensure_runtime` spawns `bin`; logs go to `<e2e_dir>/runs/<stamp>/`; the plug
  configs are base's `backends/` unless `Harness::backends` is set.

Base's own binary sets `Harness::base()`: base's repo, its three roots, the packaged kernel.

## Workspace placement

`e2e/Cargo.toml` is its own workspace, with its own `Cargo.lock`, and has **no path
dependency** on a product crate. The harness is a black-box client: it spawns the
packaged `fantastic_kernel` and speaks REST and ws to it, as a user's client does. If it
linked the kernel's codec or types, a bug in them would sit on both sides of the wire and
pass. `src/tui` path-depends on the lib crates because it hosts the kernel in process;
the harness never does. Its deps are crates already in the other lockfiles: tokio,
tokio-tungstenite, serde_json, serde_yaml, httparse, regex, chrono, rusqlite (bundled: the scripted runners read the memory store `memory.db`), libc / windows-sys.

## What a probe declares (never parsed from source)

`Probe { id, endpoints, roster, run }`:

| field | replaces | checked |
|---|---|---|
| `id` | — | equals the dir's `test.yaml` id |
| `run: fn(Ctx) -> Future<Result<Outcome>>` | the `verdict(` grep | a probe returns its verdict by type |
| `endpoints: &[VAR]` | the guessed-endpoint regex | each must be set before the run; `Ctx::endpoint` hands out only these, with no default |
| `roster: &[RosterAgent]` | the old `ast` extractor of the roster | compared with `kernel.yaml` |

The launcher refuses to run when the registry and the suite disagree: a `probe.rs`
test with no probe, an id mismatch, or a probe whose `test.yaml` is not `probe.rs`. It
also refuses a `probe.rs` test that declares `selftest:` (no Rust selftest cell yet).

Every wait is bounded: one deadline covers a whole call (the POST and its settle), and
a watch read takes its own bound. A kernel is stopped with `HostKernel::close().await`;
`Drop` does the same stop off the runtime's workers.

## The model side (`src/ai/`, wave 3a)

What a probe needs to put a MODEL in the loop of a spawned kernel, and to score it.

| module | what |
|---|---|
| `backends` | the plug: `backend(name)`, the record, `blockers()` (what an unset variable would break), `anthropic_endpoint_problem`; the think budget is `suite::THINK_BUDGET`, the one constant |
| `connect` | the AI PAIR (provider + chat), its lines, the dead-chain watch; the human, a hand, a relay |
| `drive` | send the task, follow the chain to its end: `MAX_PASSES`, `NO_PROGRESS`, the cancel of what is live |
| `passes` | an AI's passes off its own `status` events (never polled), `ChainEnd`, `QuietWatch`, `at_work` |
| `transcript` / `memstore` / `wire` | what the model said, from the agent's rows in the memory store; the leg's reads |
| `proxy` | the limits, distinct-call progress, the box print |
| `toolparse` / `grammar` | the kernel's call form (pure JSON, `{json}`), to read what the model called (the harness never links the product; cases follow `fantastic-ai/src/dialect` and `tool_parse/from_call.rs`) |
| `ctx_score` / `mem_probe` | scoring a run by what the MODEL did; the memory group's fixture |
| `scenario` | a scenario (`scenario.yaml` beside its `probe.rs`, or in a folder of E190) played against the kernel |
| `sse` | a raw wire to an operator-named endpoint (TLS: rustls) |

One owner each: the scripted model is `mocks` (`Opts::pace` makes a pass take time), a
chat's lines on its provider and on `creds` are `fixtures::provider` / `fixtures::get`, a
nonce is `fixtures::token_hex`, an agent's events are `fixtures::passes::Watch` (a
`Passes` follower taps it), the interpreter is `pyexec::python`.

Over a wire there is no provider to wrap, so the numbers come from the agent's rows. The
harness sets no per-pass caps (`pass_chars`, `pass_seconds` are gone); the kernel's own limits stay. A poll (`dump`, `ps`) is bounded
at 30 s and a failed one counts as nothing seen.

NO GUESSED ENDPOINTS, BY CONSTRUCTION. A probe reads a host only through `Ctx::endpoint`
(declared in its `Probe`, refused when unset) and a key or name only through
`probe::require_env`; neither takes a default. `clippy.toml` bans `env::var` in the probe
crate (the bin), so a fallback cannot be written; the lib allows it for its own plumbing.

Dependencies added for it (patch versions as in `src/Cargo.lock`): `tokio-rustls` 0.26.5 and
`webpki-roots` 1.0.10 (`ai::sse`, the one client that reaches a host the harness did not
spawn, https included), `sha2` 0.10.9 (the digest of a scenario's per-run nonce).

`harness/ai_drive` is the free measure of all of it: a scripted model through the
PACKAGED kernel (pass counting, the chain's end after `done`, the caps, a failed pass, and
the shared scenarios scored from the agents' own state).

## The coding group (`src/coding/`, wave 3c)

What `tests/coding/` shares. The exercises the models work on (sources, pytest files, worker
scripts) are embedded in their probes byte for byte; the exec bridge runs `python -m pytest`
on the rig.

| module | what |
|---|---|
| `rig` | a spawned kernel in a throwaway dir; the one-task run through the human (`solo`); restart on the same dir (returns the stop's exit code) |
| `arm` | the two-arm fact-survival harness: arms, `run_arm`, `both_arms`, `reboot_agent`, scoring, the messages a human sends mid-run (`Pending`, `with_pending`) |
| `plant` | a past written into an agent's memory store (placeholder-id remap, `plant_store`, fold rows), fitted to the fold trigger |
| `measure` | the fit's numbers: the system block read off a throwaway AI of the arm's own record on a scripted model; the view arithmetic copied from the product |

## The webview, the app and the gym (`src/webdriver.rs`, `src/app/`, `src/gym.rs`, wave 6)

| module | what |
|---|---|
| `webdriver` | the one W3C WebDriver client over `http.rs`: `Driver` (a group-leader process), `Session`, and `WebKitGtk` (WebKitWebDriver under xvfb) with the `js` / `until` of the CDP `Page` |
| `app::e2e` | `fantastic-e2e app-e2e --app <fantastic-app>`: the built app on a throwaway home (Linux through `tauri-driver`, macOS and Windows as a plain process) |
| `app::smoke` | `fantastic-e2e app-smoke --root <dir> -- <cmd>`: an installed app boots and its sidecar starts a canvas |
| `gym` | `fantastic-e2e gym`: the Exercism benchmark (a benchmark, not a suite test) |

The app drivers and the gym are runner subcommands, not probes: CI runs the first two on the app it just built
or installed, and the gym is a paid benchmark with its own flags and campaign log. `windows-sys` gains the
`Win32_UI_WindowsAndMessaging` feature (WM_CLOSE, the title bar's close) and no crate is added.

## Kept byte-compatible (the rig's scripts read these)

- The verdict line `\nE2E-VERDICT: PASS|FAIL — note`, `E2E-SKIP: reason`. A probe that
  ends in an error or a panic prints neither, and is reported `no verdict`.
- The run dir `e2e/runs/<%Y%m%d-%H%M%S>/<group>.<id>.log` (`:` as `@`), with the log head
  `# name · title` / `# backend=… model=…`.
- The per-test line `  PASS|FAIL|SKIP|????  <name:34> <s>s  <note>`, the final table,
  the MUTED list, the counts line.
- `SUMMARY.txt`: `state\tname\tnote`, sorted by name.
- `e2e/dist/rust/.staged`: the staging stamp.

A run with a model prints one more table, before the final one (#1284): what each paid test used, read off the
`· usage` lines of its log (`src/ai/usage.rs`), then the total. A run of free tests prints none.

## The launcher

- Flags: `--lanes` (`LANES`, else 6), `--group`, `--id` (the full id `<id>:<rt>`, the stem `<id>`, or the bare name),
  `--runtime`, `--exclude-runtime`, `--free`, `--no-model`, `--shard i/n`, `--list`,
  `--order long|short`, `--dry-run`, `--rerun-changed`. A group (one launch, `group::run`) is the unit of
  a launch: `--id <scenario>` selects the test whose `test.yaml` lists that scenario under `cases:` and runs the
  group, all of its scenarios (no env var or flag carries a scenario id to the probe). A shard that selects nothing says
  `shard selects nothing` and returns 0; an empty selection without a shard is refused.
- `--rerun-changed` (#928): of the selected tests, runs the last run's `fail` / `no verdict` ones, the ones it has no
  line for, and the ones with a file under their test dir, or under a member folder of one of their cases, that
  differs from the head the last run recorded (its `HEAD` file). A file that differs under `e2e/src/` (the launcher and the shared probe code) marks every test
  changed. With none of the three it says so and returns 0. Every run writes `HEAD` and `COVERAGE.txt` beside
  `SUMMARY.txt`: per test, its state, why it ran (failed, new, changed, or carried from the last run) and what it
  covers (title, cases).
- Scheduling:
  - free tests take no lane;
  - `long` tests take one of 2 long slots;
  - browser groups take one of `E2E_CHROME_LANES` slots;
  - `exclusive` tests run after the pool, one at a time;
  - a muted test is not run and is reported SKIP `muted #N: reason`.
- Each test is its own process (`fantastic-e2e probe <dir>`), in its own process group.
  - The stop is on NO PROGRESS, never on the clock: a test whose log gets nothing new
    for 120 s (or its `no_progress_seconds`) gets SIGTERM to the group, a kill 20 s
    later, then `FAIL — NO PROGRESS: <its last line>`.
  - A probe asked to stop stops every kernel it booted and exits 143.
  - Ctrl-C stops every lane.
- The env it sets:
  - per test: the yaml `env:`, `RUNTIME=<rt>` per runtime cell, the limits table
    (`IDLE`, `MAX_PASSES`, `NO_PROGRESS`), `MAX_TOKENS`,
    `E2E_RUN_DIR`;
  - per run: `E2E_EXCLUDE_RUNTIME`;
  - from `E2E_ARTIFACTS`: `FANTASTIC_BIN`, `FANTASTIC_TUI_RIG`, `FANTASTIC_EMBEDDER`.
- Each kernel is staged once per run, with `scripts/build/rust.sh` (the release recipe),
  or taken from `E2E_ARTIFACTS`. A product's kernel is built once per run by its own command, or
  is the file of its name in `E2E_ARTIFACTS`.

## Async only

`HostKernel::post` returns the ACK. `send` posts, then waits for the leg's `settle` on
the ws face (`SettleFollower`, live before the first POST, keyed by `re`). A result
carrying bytes rides a binary frame; `Reply { data, bytes }` holds it, never as base64.
The binary leg out (`send_blob`) is an octet body, with the rest of the envelope on
`X-Fantastic-Payload`.

## Prebuilt artifacts

`fantastic-e2e build --out <dir> [--profile debug|release] [--target <triple>]` writes what
`E2E_ARTIFACTS=<dir>` consumes (`src/build_out.rs`): the kernel tarball with the probe
switch (built by `scripts/build/rust.sh`, the recipe a local run stages with), the
`fantastic` CLI (`scripts/build/cli.sh`), `fantastic-debug` and `fantastic-release` (it in both profiles), `screenshot`, `embedder`
and one `fantastic-tui-<features|none>` per tui scenario feature set. CI and the GPU
launcher build once with it and run the suite on exactly those.
