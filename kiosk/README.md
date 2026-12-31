# kiosk — fantastic OS, a kernel derived from fantastic

The kiosk is the fantastic base plus the machine's agents (`power`, `network`,
`audio`, `displays`, `notifications`, `lock`). It is built ON the base and the base
knows nothing about it. This folder is also the reference for **extending fantastic
from outside**: it uses only what any outside project can use (the base's public
crates, its record format, an agent record's `view`) and changes no base source file.

## How it is put together

1. **A crate that adds bundles.** `fantastic-kiosk` (its own Cargo workspace, outside
   the base's) depends on the base as a git dependency (`Cargo.toml`, never a `path`
   into `../src`): `fantastic-tui` is the whole shell as a library, `fantastic-kernel`
   is what a bundle is written against. The bundles live here:
   `src/fantastic-system-agents` (one bundle per agent, every OS call in
   `sys/linux`) and `src/fantastic-system` (their pure models, no I/O).
2. **The binary** is the base's entry with the kiosk's bundles (`src/main.rs`):
   `fantastic_tui::main_with(args, &[fantastic_kiosk::register])`. `register` is the
   base's `Extra`: it adds the six handler modules to the registry after the stock set,
   so a record naming `power.tools` hydrates into a live agent.
3. **The records.** `main.rs` writes a fresh state folder with the base's
   `fantastic_tui::seed_dir_with` (#480): the base's tree first, then the kiosk's
   `src/blueprint.yaml`. It puts the six agents, with fixed ids, under the base's
   `sidebar` agent, and names the sidebar on every canvas. The page's socket
   (`canvas_ws`) already holds a line on the sidebar, which covers them, so the kiosk
   writes no grant lines. A canvas holds none: an AI agent on a canvas does not reach
   the six until a person writes a line. A view is the bundle's renderer, not a record
   field.
4. **Tests.** `cargo test --workspace --locked` in this folder: the pure models, each
   bundle against a fake port and fixtures (`tests/fake_*.rs`), the boundary
   (`tests/boundary.rs`: the base's dependency closure has none of the six agents'
   crates, the kiosk's has both, and `register` adds exactly the six handler modules),
   the seed and the renderers (`src/lib.rs`), and who reaches the six on a booted kernel
   (`tests/placement.rs`). `cargo test -p fantastic-system-agents --locked -- --ignored`
   runs the D-Bus tests on private buses (needs `dbus-daemon`; CI:
   `.github/workflows/kiosk.yml`). E91 (`e2e/tests/canvas/E91_system_views`) is the
   browser test of the six views.

## Build

```sh
cd kiosk
cargo build --workspace --locked   # target/debug/fantastic-kiosk
```

`Cargo.toml` pins the base to one git revision, and `Cargo.lock` is committed. To build
against a local checkout (this repository's `src/`), copy `.cargo/config.toml.example` to
`.cargo/config.toml`; commit neither the copy nor the `Cargo.lock` such a build writes.

The image installs the binary as `/usr/bin/fantastic` (`os/README.md`).

## What moved here from the base

| from the base | to |
|---|---|
| `src/tui/bundles/fantastic-system-agents`, `src/tui/crates/fantastic-system` | `src/fantastic-system-agents`, `src/fantastic-system` |
| `kern/system.rs` (the `system` recipe) | `src/lib.rs` (`register`) |
| `os/` (session, mkosi, QEMU checks), `scripts/build/os.sh`, the session half of `scripts/build/deb.sh` | `os/` (`os/build/debs.sh` builds the packages; `os/build/os.sh` the image) |
| `docs/system.md` (`fantastic readme system`) | `docs/system.md` |
| E91 `system_views` | `e2e/tests/` |
| CI job "system agents (fake bus)", the `debs`/`os` jobs of `build.yml` | `.github/workflows/kiosk.yml` (`session-package`, `image`) (checked by `e2e/src/ci/workflows.rs`) |

## Open steps

- **The QEMU checks** (`e2e/src/ci/boot.rs`, `e2e/src/ci/system.rs`) still expect a home
  kernel in the app and its page. The next step moves them to the system canvas; until
  then the `image` job of `kiosk.yml` cannot pass.
- **The views in the left column**: the base's agents list takes the column's whole height,
  so the six views are mounted below the visible area. `Full` in that list and a click on
  a row opens a view in the main pane. Showing them in the column needs a change in the base.
- **`fantastic readme system`**: `src/tui/src/readme.rs` `CLI_DOCS` is a fixed list; the
  kiosk's doc (`docs/system.md`) has no way into the binary's readme.
