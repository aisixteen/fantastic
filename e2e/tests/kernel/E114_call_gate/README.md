# `call_gate` (E114) — the call gate's answers, over the wire

Free: no model. `user_probe` agents (`send` dispatches AS the agent) under the
REST leg on the packaged rust host, so each call under test has a real agent
caller. Two checks stay here: a caller holding no line gets the unknown answer,
byte-identical to a missing id, and a line passes; and the REST leg is an agent
too (a verb its line lacks → `not_allowed` naming it, no `create` line on the
root → `not_allowed` naming `handler_module`).

The rest of the gate's table (levels, position, `$parent`, siblings, the writer
subset, the cap, never upward, the line shape at the write, ids reusable) is in
`fantastic-kernel`'s unit tests, `src/send/wire_tests.rs`; the solver's table is
in its `authz` tests.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id call_gate:rust --lanes 999
```
