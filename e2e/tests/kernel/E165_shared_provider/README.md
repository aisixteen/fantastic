# `shared_provider` (E165) — two chats on one provider

Free: no model. Scripted OpenAI-compatible servers (`e2e/src/mocks/vllm.rs`) answer for ONE
`vllm_backend` provider; two `ai_chat.tools` chats name it (#632). Rust lane only
(`runtimes: [rust]`), driven over `web_rest` on the packaged host.

1. **lines** — the creator (the `rest` leg) names the provider for each chat and writes the
   chat's own line on it (`can: {shared_prov: {call: [complete, watch, capabilities]}}`); the
   provider's record is unchanged by either create; a writer `w` holding `update: [can]` on
   `chat_b` but no line on the provider cannot hand `chat_b` a line on it.
2. **the provider's knobs** — the request knobs live on the provider (#632): each chat's request
   carries the provider's `temperature` (0.3) and `max_tokens` (8192); a knob the provider leaves
   out (`top_k`) is not sent; a chat whose create names a knob is refused, naming it.
3. **KV accounting** — the provider's `reflect` shows both conversations live on its endpoint.
4. **lifecycle** — the provider's `endpoint` changed to a second server: the next request of a
   chat on it goes there; both chats deleted, the provider stays.

```sh
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E165_shared_provider
```
