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
3. **The records.** The first run is seeded from the kiosk's blueprint with the base's
   `fantastic_tui::seed_dir_with` (#480): `main.rs` calls it with `src/blueprint.yaml` on the state folder the
   command line names (`state_dir_of`, when `starts_kernel`) before `main_with`. Each agent sits under `user` with its fixed id;
   `user` calls its children by position, so the records carry no lines. A view is the
   bundle's renderer, not a record field.
4. **Tests.** `cargo test --workspace` in this folder: the pure models, each bundle
   against a fake bus/fixtures (`tests/fake_*.rs`), the boundary (`tests/boundary.rs`:
   the base's dependency closure has none of the six agents' crates, the kiosk's has
   both, and `register` adds exactly the six handler modules), and the seed and the
   renderers (`src/lib.rs`). `cargo test -p fantastic-system-agents -- --ignored` runs the D-Bus
   tests (needs `dbus-daemon` and `python3-dbusmock`; CI: `.github/workflows/kiosk.yml`).
   E91 (`e2e/tests/canvas/E91_system_views`) drives the six cells in a real browser against
   the kiosk binary: `FANTASTIC_BIN=$PWD/target/debug/fantastic-kiosk CHROME=<chrome>
   cargo run --manifest-path e2e/Cargo.toml --locked -- --id system_views` from the repo root.

## Build

```sh
cd kiosk
cargo build --workspace            # target/debug/fantastic-kiosk
```

The base is taken from its git branch `main`. To build against a local checkout (this
repository's `src/`), copy `.cargo/config.toml.example` to `.cargo/config.toml` (not
committed). There is no committed `Cargo.lock` yet (`.gitignore` holds it back; the boundary test reads the
one a build makes): it is committed once the base without the
system agents is on `main` (a lock made against a patched checkout names no commit).

The image installs the binary as `/usr/bin/fantastic` (the app's sidecar path).

## What moved here from the base

| from the base | to |
|---|---|
| `src/tui/bundles/fantastic-system-agents`, `src/tui/crates/fantastic-system` | `src/fantastic-system-agents`, `src/fantastic-system` |
| `kern/system.rs` (the `system` recipe) | `src/lib.rs` (`register`) |
| `os/` (session, mkosi, QEMU checks), `scripts/build/os.sh`, the session half of `scripts/build/deb.sh` | `os/` (`os/build/debs.sh` builds the packages; `os/build/os.sh` the image) |
| `docs/system.md` (`fantastic readme system`) | `docs/system.md` |
| E91 `system_views` | `e2e/tests/` |
| CI job "system agents (fake bus)", the `debs`/`os` jobs of `build.yml` | `.github/workflows/kiosk.yml` (`session-package`, `image`) (checked by `e2e/src/ci/workflows.rs`) |

## Open steps (what the base has to give first)

The base is not changed to make these work; each is a generic gap, to be its own issue.

- **`lock` reach**: `lock` is `user`'s child. `user` calls it by position, and so does any
  agent holding a line on `user` (a line covers the target's subtree). A screen that covers
  itself while `lock` says locked, and a post-boot hook, are not in the base.
- **The popup's host tiles** (a tile per agent that places its view):
  `action_popup.js` (the `system` pick and `Presets.system`) and `canvas.js` (`presets`, `onPick`),
  fed by `backend presets` (`src/tui/bundles/fantastic-canvas`). No generic "host agents offered as tiles".
- **`fantastic readme system`**: `src/tui/src/readme.rs` `CLI_DOCS` is a fixed list; the kiosk's
  doc (`docs/system.md`) has no way into the binary's readme.
- **`os/`** is `kiosk/os/` now (image, session package, QEMU checks, `build/debs.sh`, `build/os.sh`); the app's flag is `--fullscreen` and the base's workflows name no kiosk.
