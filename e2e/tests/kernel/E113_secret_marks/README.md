# `secret_marks` (E113) — secret marks on a send item, over the wire

Free: no model. A `file_bridge` under the REST leg on the packaged host of
`RUNTIME`; marked calls arrive through both wire faces (REST
`X-Fantastic-Secret`, a ws `call` frame's `secret`) and a nested mark rides an
`update_agent`. It proves the handler gets the CLEAR value (file on disk,
read-back, stored record) while the call rows in the memory store (both the
onward call and the leg's `inbound_call`, marked under `item.payload.`), the
state stream (`payload`, `summary`) and the inbox mirror to a watcher show
`[secret]`; a mark naming nothing is skipped; a malformed field or a `type` mark
is `bad_arg` `secret` and the refused write never runs. The checks are listed in
`probe.rs`'s header.

```sh
# from the repo root
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id secret_marks
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E113_secret_marks
```
