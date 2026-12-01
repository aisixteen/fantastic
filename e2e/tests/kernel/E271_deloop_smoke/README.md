# `deloop_smoke` (E271) — the de-looped AI agents and the script executor

Free: no model. It runs the host binary (the in-image proof is `container-check`). On the packaged kernel: `ai_chat` carries the context verbs and no `refresh_menu`, the catalog carries the AI backends and `exec_bridge`, and a durable authored agent on `exec_bridge` boots and is addressable (`queued`). Ported from the former Python `integration_tests/container/test_deloop_smoke.py`. The checks are listed in `probe.rs`.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --only-free --id deloop_smoke
```
