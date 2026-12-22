# `dialect_peer` (E345)

Free, Rust lane: no model, no fixture. Two kernels joined by a bridge; the chat runs on one, the file agent on the other.

The chats and the writer of the forms: `e2e/src/kernel_fx/dialects.rs`, `e2e/src/ai/forms.rs`. The unit
twins are in `fantastic-ai/src/dialect/tests*.rs` and `fantastic-tui`'s `kern/host.rs`.

Run (when the owner runs e2e): `--no-model --id dialect_peer`.
