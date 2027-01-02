# `scripted_ai` (E119) — an AI agent's call loop against a scripted model

Free: no model. A local OpenAI-compatible server (`e2e/src/mocks/vllm.rs`, extended in
`probe.rs` with vLLM's thought channel `reasoning_content`) answers from a fixed
script; the kernel's own `ai_chat.tools` chat (ai_core), completing through a `vllm_backend` provider, runs the chain on the
PACKAGED host of `RUNTIME`, driven over `web_rest`. Every record field the backend
needs is set explicitly (`endpoint`, `model`, `context_window`, `kv_slots`,
`kv_overflow` on the provider; `max_tokens` on the chat, #632), so nothing is read
from the server.

The AI's own `can` lines reach `memory`, `files`, its provider and `reflect` on
the root; nothing is written on a target.

The script: a `reflect` call on the root (its reply, the root's id and none of
its guid, is the next request's user message) → a `file_bridge` `write` (the bytes land verbatim) →
one pass of three attempts, re-asked inside it (#766, `CALL_RETRIES = 2`): a call written
wrong (a foreign call-tag form; the re-ask is the same messages plus the attempt
as written and the compiler-style report; nothing runs),
then a call with text after its JSON (the second re-ask adds it and its fault), then a
call inside the thought beside a real one in the answer (accepted; the thought's call is
not dispatched; the stored history has no thought) → a plain answer with no call, which
is asked about once (#1527: its request, the answer, the note) and, with nothing added, ends the
chain as it stands (no attempt kept). A later message is answered
with a thought and nothing else: that pass fails at once with its error and is not asked
again. After
the accepted attempt no request and no stored row holds either failed attempt or a report.
A thought shows in the next request as its autofold marker (`<thought id="N" tokens="…"/>`,
#556, map-once) at the top of the next user-side message, never in an assistant message. The checks are listed in `probe.rs`'s header.

```sh
# from the repo root
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id scripted_ai --lanes 3
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E119_scripted_ai
```
