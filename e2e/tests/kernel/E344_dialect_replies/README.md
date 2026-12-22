# `dialect_replies` (E344)

Free, Rust lane: no model, no fixture. One chat per call form reads replies of every kind; the request its model receives holds each in the chat's form, the file's lines unchanged, and no call of another form.

The chats and the writer of the forms: `e2e/src/kernel_fx/dialects.rs`, `e2e/src/ai/forms.rs`. The unit
twins are in `fantastic-ai/src/dialect/tests*.rs` and `fantastic-tui`'s `kern/host.rs`.

Run (when the owner runs e2e): `--no-model --id dialect_replies`.
