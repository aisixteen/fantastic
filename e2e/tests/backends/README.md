# `backends/` — the inference plug, measured at the wire and through the kernel

Every other group measures a model doing work; this one measures the PLUG the work
rides on. A wire fault and a kernel fault look identical from inside a long probe (an
empty pass, a chain that dies), so each wire is first measured RAW — no kernel, no
provider — and then the provider is measured as ai_core uses it.

| test | backend | what it measures |
|---|---|---|
| `provider_contract` (E97) | any | through three live AI agents: tokens stream, a call runs and its reply lands, the answer carries a planted word, no stored row carries thinking; a 16-token budget makes the main pass FAIL naming the cut with no assistant row stored; `ps` → `cancel` mid-stream settles `cancelled`, closes `done/cancelled`, and stops the tokens |
| `system_prompt_file` (E99) | none (free) | NO MODEL — a scripted Responses endpoint records each request's `instructions`; on rust (packaged host, `web_rest`; a chat `ai_chat.tools` completes through each provider agent): an AI agent's `file_bridge_id` (a file view on a `file_bridge`) + `system_prompt_file` (the view's path), read THROUGH the view as the agent with the view's own verbs (`read`, `watch`) — placeholders filled (`{store}`, `{self}`, an unknown `{…}` kept), an editor's save and an atomic save live on a following pass (the view's `watch`), record `system_prompt` > file > default, `{self}\n\n{howto}` == the default block byte for byte; nothing set (or `file_bridge_id` alone) → the default block; set and unusable — the file deleted, a view the chat holds no line on (the unknown answer), a path with no `file_bridge_id` — → the pass FAILS loud (`reason: invalid_meta`, the model never called, reflect `system_prompt_file_error`); the line written into the chat's `can` → the file reads; a sibling holding only a `pf` line gets the unknown answer from `creds` and its reflect of `pf` lists only its line's verbs; a malformed value refused at the write |

The raw Responses wire, the provider mocks and the transport retries are unit tests in
the crates that own them (`fantastic-responses-backend`, the anthropic/ollama/vllm
backends, `fantastic-ai` `tests_retries.rs`); their probes (E96, E101, E127) are gone.

## Running

`system_prompt_file` needs no plug: `cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id system_prompt_file --lanes 999`
(or `RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/backends/E99_system_prompt_file`).

```sh
# from the repo root
set -a; . e2e/backends/connection.local.env; set +a

# the Responses plug — its own URL and key names, nothing guessed
BACKEND=responses RESPONSES_ENDPOINT=<…/v1/responses> OPENAI_API_KEY=<key> \
  cargo run --manifest-path e2e/Cargo.toml --locked -- --group backends --lanes 1

# the vLLM plug — `provider_contract` only (there is no raw vLLM wire probe)
BACKEND=vllm VLLM_ENDPOINT=<…/v1> VLLM_KV_SLOTS=<n> VLLM_KV_OVERFLOW=<evict|reject> \
  cargo run --manifest-path e2e/Cargo.toml --locked -- --group backends --id provider_contract --lanes 1
```
