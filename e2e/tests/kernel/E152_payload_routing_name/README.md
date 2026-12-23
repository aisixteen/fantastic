# `payload_routing_name` (E152) — a routing name beside `routing` reaches its target (#528)

Free, Rust lane: no model, no fixture. A scripted vllm plug plays the model of one `ai_chat.tools`
chat on the PACKAGED host; the target is the kernel's own `create_agent`, which takes `id` (the new
agent's id), and `id` is also a routing name (the call's label).

- The routing form (`routing` with a label `id`, and beside it the verb with its own `id`): the
  new agent exists under the verb's id, and the label is nowhere on its record.
- The inline form of the same call (no `routing`): the reader refuses it, the refusal names what
  is missing, and nothing is created. (The unit twins are `fantastic-ai`
  `tests.rs` `a_routing_name_beside_the_routing_is_delivered` and
  `an_inline_send_is_refused_and_nothing_reaches_the_target`.)
- The routing form with its `arguments` written as their JSON text (#1345): the call runs, and
  the agent exists.

Run (when the owner runs e2e): `--no-model --id payload_routing_name`.
