# `setup_mcp` (E371): a chat set up by the person's AI agent, over MCP

Free: no model. The product binary runs a fresh project (`fantastic canvas`, no browser), whose
chat `lead` has no AI and asks who sets it up. The person answers as the page does. Scripted MCP
clients (`fantastic mcp` over stdio, attached to that kernel) are the person's AI agent. A
scripted model server (`e2e/src/mocks`, the vLLM form) is what the chat ends up on.

- Off by default: no such agent, and a client that connects gets the everyday instructions.
- The person picks `Expose MCP`: one MCP agent is there, named in the setup's record, and the
  chat shows the command. A client started with that command is told how to do the setup; the
  one that was connected before stays as it was.
- The client sends the very line its instructions give, filled in: the provider is made. What it
  was not given is refused: the chat's record, a key, another MCP agent.
- The person presses `Check`: the server wants a key, and the failed test ends nothing. The key is
  saved with the command the chat shows (`fantastic send`, still the everyday agent's: the setup's
  own may not save one). `Apply`: the chat runs on that provider. The MCP agent is
  gone, the field is empty, and its client reads the end of the session.
- The client that was there before still answers, and a new one gets the everyday instructions.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id setup_mcp --lanes 999
```
