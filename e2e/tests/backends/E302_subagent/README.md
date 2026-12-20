# `subagent` (E302) — a child made as a copy of its parent (#1196)

No model, `costs: free`, Rust lane. The shared vLLM mock plays the model; the kernel's own
`openai_backend` provider and one `ai_chat.tools` lead (`sa_lead`) over `web_rest`, holding
a `create` line, with `context_titles`, `line_summaries` and `repeat_check` set (the
request knobs are the provider's, #632).

- **copy**: the lead's model sends `subagent {id, fields: {line_summaries}}` to itself. The
  child runs on the lead's provider and model with its `context_titles` and `repeat_check`,
  the `line_summaries` named in `fields`, the lead's `can` lines, and `send` on `$parent`.
- **reach**: the child's model sends its parent a message; the lead's next request carries it.
- **fork**: `subagent {fork: true}`: the reply names how many rows were copied (more than none).

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id subagent --lanes 1
```
