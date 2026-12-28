# `failed_pass_retry` (E137) — a failed pass is retried only on the link (#533, #795)

Free: no model. A scripted OpenAI-compatible server (`e2e/src/mocks/vllm.rs`; the probe
adds a stream cut with `finish_reason: length`) plays a provider that fails, on the
PACKAGED host of `RUNTIME`, over `web_rest`: an `ai_chat.tools` chat naming a `vllm_backend` provider (`provider_id`, #521), with `transport_retries: 1`.

1. HTTP 500 once, then a plain `done`: the second request is the same pass retried on
   the link; it answers, and the history holds no `error` row; the chain settles.
2. A stream cut at `max_tokens` (`finish_reason: length`): no link failure, so one
   request; the history holds one `error` row naming `max_tokens`.
3. HTTP 500 on EVERY request: exactly `1 + transport_retries` (2) requests, then the
   pass fails (the agent is idle, no request follows). The `failed` status event
   itself is not readable over `web_rest`; the unit tests assert it.
4. HTTP 429 stating `Retry-After: 4` (#1320), then a plain `done`: the retry reaches the
   server no earlier than 4 s after the refused request (the chat's own first backoff is
   2 s), it answers, and no `error` row is added.

```sh
# from the repo root
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id failed_pass_retry --lanes 2
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E137_failed_pass_retry
```
