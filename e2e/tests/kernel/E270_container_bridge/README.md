# `container_bridge` (E270) — container to container

Two containers of the shipped image, each published on the host; A's `ws_bridge` dials B at the host-gateway name and a forwarded `reflect` returns B's root. Ported from the former Python `integration_tests/bridge`. Skips by name without podman/docker or the image (`FANTASTIC_IMAGE`, default `fantastic:latest`). Muted with `#763` like the other cross-kernel peer tests. The checks are listed in `probe.rs`.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --only-free --id container_bridge
```
