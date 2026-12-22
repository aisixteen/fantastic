# `call_fault_forms` (E303) — call faults, told in each call form (#1159, #1313)

Free, Rust lane: no model, no fixture. Scripted vllm plugs play the models of three
`ai_chat.tools` chats on the PACKAGED host: `call_form` `json`, `xml`, and a model with a form of its own.

- The first answer of each chat is a call that names no tool, written in the chat's own form.
- The second request holds the hinter's report: it opens with the malformed-call head, shows a
  `send` in the chat's own form and holds no call of another form.
- The second answer ends with `done`: the chat settles after two requests.
- The `xml` chat then writes a call for each way its elements can be written wrong (no closer, text
  between values, a key twice, values beside items, a broken opener, a closer of nothing, JSON inside
  an element): each report names it.

The unit twin is `every_fault_in_both_forms_gives_the_same_fields` in
`fantastic-ai/src/model_format/tests_hint.rs`.

Run (when the owner runs e2e): `--no-model --id call_fault_forms`.
