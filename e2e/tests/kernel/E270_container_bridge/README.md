# `container_bridge` (E270) — container to container

Two containers of the shipped image, each published on the host; A's `ws_bridge` dials B at the host-gateway name and a forwarded `reflect` returns B's root. Skips by name without podman/docker or the image (`FANTASTIC_IMAGE`, default `fantastic:latest`). Nothing in it needs the peer addresses of `#763` (`<guid>|<agent>`): the call goes through A's own bridge with `forward`. The checks are listed in `probe.rs`.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id container_bridge
```
