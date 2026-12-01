# `serve_frontend` (E272) — the frontend artifact through a file agent

Free: no model. A host with no view bundle serves `bundle.min.js` out of `src/lib/ts/dist/js_kernel.zip` through a `file_bridge`; the served bytes match the sha256 in the artifact's own `readme.md`. Skips by name without the zip (`sh src/lib/ts/scripts/pack.sh`) or `unzip`. Ported from the former Python `integration_tests/decoupling/test_serve_frontend.py`.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --only-free --id serve_frontend
```
