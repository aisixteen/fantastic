# `dialect_calls_carried` (E342)

Free, Rust lane: no model, no fixture. One chat per call form schedules a call that holds a list and integers and fires it, calls a program agent's verb and a mock MCP tool, both with an integer, a yes/no, a list and a referenced type.

The chats and the writer of the forms: `e2e/src/kernel_fx/dialects.rs`, `e2e/src/ai/forms.rs`. The unit
twins are in `fantastic-ai/src/dialect/tests*.rs` and `fantastic-tui`'s `kern/host.rs`.

Run (when the owner runs e2e): `--no-model --id dialect_calls_carried`.
