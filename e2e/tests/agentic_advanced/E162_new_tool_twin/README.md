# `new_tool_twin` (E162) — an AI writes a new agent and uses it as a tool, scripted

Free: no model. The twin of `new_tool` (E160, #727): the same mechanics, driven by a
scripted model, so they are covered on every free run. A local OpenAI-compatible
server (`e2e/src/mocks`) answers from a fixed script; the kernel's own
`ai_chat.tools` chat, completing through a `vllm_backend` provider, runs the chain
on the packaged rust host, driven over `web_rest`.

The script is the call sequence E160 asks a model to find:

1. `write` the program folder through the `bundles` file agent (rooted at
   `.fantastic/bundles/`): the program `agent.py` and the helper `fantastic_agent.py`;
2. `kernel` `create_agent` of a `py_agent` (`handler_module` `py_agent.tools`) under the
   AI, the program on the record (`command`, `args`, `folder`, `verbs` as `{doc,
   schema}`), `file_bridge_id` `bundles`, and in its `agents` the exec agent that runs it,
   whose one line lets it answer `sha`; its own `can` is `list` on `bundles`: the AI's `create` line on itself names both
   bundles, and the new agents are in its tree (position);
3. `kernel` `update_agent` of the AI's own `can`, widened with a line on `sha`:
   refused, `not_allowed` naming `can` (an agent never writes its own `can`);
4. `sha` `reflect part=schema` (#719);
5. `sha` `sha256` on a token minted at test time;
6. the answer with the digest, then an answer with no call.

Checks: the files land verbatim; the record exists (handler_module `py_agent.tools`,
parent, `command`, `args`, `folder`, `verbs`); the self-widening is
`not_allowed` naming `can` and the AI's `can` is unchanged; `reflect part=schema` declares the
verb and the AI's reflect reply carried it; the verb's reply carries the SHA-256 the
harness computes; the AI's stored answer carries it; no request follows `done`; the
lines are exact (E160's `grant_faults`: the AI's `can` is unchanged, the new agent's
`can` holds no `*`, it is under the AI), and the same scorer flags a `*` planted on
`sha` and a line the AI widened its own `can` with; E160's own `score` passes this
run, so the model test's scoring is proven passable by a perfect actor.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id new_tool_twin
```
