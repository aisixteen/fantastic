# Coverage of the kiosk's own issues

Rows moved from the base's `docs/coverage.md` with the image's checks (#475). The checks moved to Rust (#822): the tests are the units of `e2e/src/ci/` (`cargo test --manifest-path e2e/Cargo.toml --locked --lib ci::`).

| issue | behaviour | closing PR(s) | unit tests | e2e | status |
|---|---|---|---|---|---|
| #54 | Phase 9 — fantastic OS: Debian headless kiosk image | #130 | `a_bad_run_file_is_refused` in `e2e/src/ci/boot.rs`<br>`a_protocol_error_is_not_yet_served` in `e2e/src/ci/boot.rs`<br>`a_bad_run_file_is_refused` in `e2e/src/ci/boot.rs`<br>`an_error_frame_for_the_call_fails` in `e2e/src/ci/kclient.rs`<br>+45 more in the same PR(s) | deferred to the e2e phase | units only |
| #163 | os: unit tests for the boot check's socket and guest-agent helpers | #333 | `a_socket_closed_by_qemu_fails` in `e2e/src/ci/qemu.rs`<br>`the_canvas_must_be_adopted_with_the_same_pid` in `e2e/src/ci/boot.rs`<br>`a_channel_not_connectable` in `e2e/src/ci/qemu.rs`<br>`guest_agent_errors_are_failures` in `e2e/src/ci/qemu.rs`<br>+10 more in the same PR(s) | deferred to the e2e phase | units only |
