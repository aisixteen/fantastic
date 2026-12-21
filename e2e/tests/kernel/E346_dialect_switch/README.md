# `dialect_switch` (E346)

Free, Rust lane: no model, no fixture. One chat, one sqlite store, a restart before each change.

The chats and the writer of the forms: `e2e/src/kernel_fx/dialects.rs`, `e2e/src/ai/forms.rs`. The unit
twins are in `fantastic-ai/src/dialect/tests*.rs` and `fantastic-tui`'s `kern/host.rs`.

Run (when the owner runs e2e): `--no-model --id dialect_switch`.
