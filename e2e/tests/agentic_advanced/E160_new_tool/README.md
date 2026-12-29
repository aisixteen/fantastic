# `new_tool` (E160) — the model writes a new agent and uses it as a tool

Costs passes. Evidence for #727: tools are not a fixed set. The model is given a need
no agent meets — a verb that computes a SHA-256 hex digest — and a token minted at
test time, so the digest cannot be known without running code.

The fixture gives the AI `reflect` on the root, a `create` line on itself (`py_agent.tools`
and `exec_bridge.tools` of any id: the agents the model makes have none yet; the line forces the
exec agent's `inherit_env` to `PATH` and `HOME`, so the program never gets the run's key), a file agent `bundles` serving
`.fantastic/bundles/` (where it writes its program), and the human (`user`). No exec agent, no
`*` on the root. The task names none of the route.

The program goes live through `create_agent` with `handler_module` `py_agent.tools`:
`command` (one word), `args`, `verbs` (`{doc, schema}`), `folder`, and the two agents it
goes through (`exec_bridge_id`, `file_bridge_id`), made with it, on the record.

Scored (hard): a new agent exists whose record is a py_agent (`command`, `args`, `verbs`,
`folder`); the model called a verb that record declares, on it, and the reply carried the digest; the
model's passes carry the digest; the lines are exact (`grant_faults`: the AI's `can`
after the run is the one it started with, nothing in the new agent's `can` hands out
`*`, and the new agent is under the AI, so the AI reaches it by position). Reported:
a docs reflect of the new agent (`tier`/`verb`/`part`) before its first call (with
`part`), passes.

The free twin `new_tool_twin` (E162) scripts the same sequence without a model and
runs this probe's `score` on it (`agentic/new_tool.rs`); the free `agentic_new_tool` harness test proves a perfect actor passes it and two wrong ones fail.

```sh
BACKEND=… cargo run --manifest-path e2e/Cargo.toml --locked -- --id new_tool
```
