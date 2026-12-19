# `call_fault_forms` (E303) — one call fault, told in each call form (#1159)

Free, Rust lane: no model, no fixture. A scripted vllm plug plays the model of an `ai_chat.tools`
chat on the PACKAGED host, once with `call_form` `json` (absent) and once with `xml`.

- The first answer of each chat is a call that names no tool, written in the chat's own form.
- The second request holds the hinter's report: it opens with the malformed-call head, shows a
  `send` in the chat's own form and holds no syntax of the other form.
- The second answer ends with `done`: the chat settles after two requests.

The unit twin is `every_fault_in_both_forms_gives_the_same_fields` in
`fantastic-ai/src/model_format/tests_hint.rs`.

Run (when the owner runs e2e): `--no-model --id call_fault_forms`.
