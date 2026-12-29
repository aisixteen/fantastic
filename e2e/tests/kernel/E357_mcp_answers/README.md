# `mcp_answers` (E357): a chat's question, answered from an MCP client

Free: no model. A scripted model server (`e2e/src/mocks`, the vLLM form) plays the model of
one chat in the product binary (`fantastic canvas`, no browser). The person writes to the
chat as the page does, and a scripted MCP client (`fantastic mcp` over stdio, attached to
that kernel, as a coding CLI is) answers what the chat asks.

The chat asks two questions, one after the other. Then:

- a client whose leg may only read the chat's questions (`call: [inquiries]`) sees both, is
  refused when it answers, and both stay open; the model gets nothing;
- the kernel starts again with a leg that may also `send` to the chat: the client reads both
  questions and answers the second one with its `re`;
- the model's next request holds that answer, from the client's leg and under that
  question's number, and the chat's own next line goes by it;
- the second question is closed and the first is still open;
- the page's answer to the second question comes too late: it is refused and not stored.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id mcp_answers --lanes 999
```
