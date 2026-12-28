# `real_relay` (E274) — the relay matrix against the real relay kernel

Free: no model. `RELAYD` names our relay binary (`relayd`); without it the test skips by name. Two packaged kernels with a `relay_connector` each: any-to-any forward, an outsider's wrong password refused at the dial, a sealed leg refusing one direction, and both legs back after the relay restarts. Dropped from the original matrix, each named: `relay_directory` (Rust units `tests_relay_directory.rs`), `kernelgroup_typing` and the password-group member forward (Rust units `tests_relay_credentials.rs`; the group-token gate is the old grant model), raw-bytes streaming (E118's stub relay carries binary frames). The stub-relay half is `kernel_bridges` (E118). Nothing in it needs the peer addresses of `#763` (`<guid>|<agent>`): every call goes through the kernel's own leg with `forward`.

```sh
RELAYD=/path/to/relayd cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id real_relay
```
