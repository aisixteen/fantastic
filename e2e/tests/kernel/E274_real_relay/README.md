# `real_relay` (E274) — kernels through the real relay

Free: no model. `RELAY` names the relay's program, a kernel of its own with the bundle `relay.tools`; without it the test skips by name. Two packaged kernels with a `relay_connector` each: a forward both ways, an outsider's wrong password refused at the dial, a leg without its line refusing one direction, a call to a kernel that left ending at once, and both legs back after the relay restarts. The rest of the relay's contract is in its own units and in the base's (`tests_relay_directory.rs`, `tests_relay_credentials.rs`, `tests_relay_blip.rs`); binary frames go through the stub relay of `kernel_bridges` (E118).

```sh
RELAY=/path/to/the/relay cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id real_relay
```
