# `backends/` — the inference plug, measured at the wire and through the kernel

Every other group measures a model doing work; this one measures the PLUG the work
rides on. A wire fault and a kernel fault look identical from inside a long probe (an
empty pass, a chain that dies), so each wire is first measured RAW — no kernel, no
provider — and then the provider is measured as ai_core uses it.

| test | backend | what it measures |
|---|---|---|
| `wire_responses` (E96) | `responses` only | the Responses API: non-stream `object:response`/`completed` with an `output_text` message; stream `response.created … response.completed`, rising `sequence_number`, deltas == `output_text.done` == the final message, reasoning before output; a `max_output_tokens` cut ends `response.incomplete` (streamed and not); 400 for native `tools`, `store:true`, `previous_response_id` |
| `provider_contract` (E97) | any | through three live AI agents: tokens stream, a call runs and its reply lands, the answer carries a planted word, no stored row carries thinking; a 16-token budget makes the main pass FAIL naming the cut with no assistant row stored; `ps` → `cancel` mid-stream settles `cancelled`, closes `done/cancelled`, and stops the tokens |
| `thought_cache` (E300) | `anthropic` only | through one live AI chat with adaptive thinking shown, over three short messages: from each answer row's `attributes.window`, every later request reads from the provider's cache at least what the one before it read and wrote (the prefix stays byte-equal after a thought folds, so it is never written again), and `cache_read` grows; an answer before the last request holds a thought |
| `system_prompt_file` (E99) | none (free) | NO MODEL — a scripted Responses endpoint records each request's `instructions`; on rust (packaged host, `web_rest`; a chat `ai_chat.tools` completes through each provider agent): an AI agent's `file_bridge_id` (a file view on a `file_bridge`) + `system_prompt_file` (the view's path), read THROUGH the view as the agent with the view's own verbs (`read`, `watch`) — placeholders filled (`{store}`, `{self}`, an unknown `{…}` kept), an editor's save and an atomic save the block after a restart, record `system_prompt` > file > default, `{self}\n\n{howto}` == the default block byte for byte; nothing set (or `file_bridge_id` alone) → the default block; set and unusable — the file deleted, a view the chat holds no line on (the unknown answer), a path with no `file_bridge_id` — → the pass FAILS loud (`reason: invalid_meta`, the model never called, reflect `system_prompt_file_error`); the line written into the chat's `can` → the file reads; a sibling holding only a `pf` line gets the unknown answer from `creds` and its reflect of `pf` lists only its line's verbs; a malformed value refused at the write |
| `provider_mocks` (E101) | none (free) | NO MODEL — the provider mocks against the kernel's own backends on rust (packaged host, `web_rest`): the key never in the ledger nor in any file of the state folder after the kernel stops; a sibling with no line gets the unknown answer from `creds` and from each provider. Stays whole-product: the state-folder scan and the packaged host have no unit counterpart; the per-provider pass, probe, key-header and HTTP 500/401 steps are unit tests in the backend crates |
| `images_openai_wire` (E295) | none (free) | NO MODEL — the shared vLLM mock (an OpenAI-compatible chat server) records each request; on rust (packaged host, `web_rest`) an `openai_backend` and a `vllm_backend` provider, each with an `ai_chat.tools` chat that reads `red.png` through its `file_bridge_id`: the provider's `capabilities` setting (in its store) says `images: true` → the send's image is the first part of the user message as an `image_url` `data:` URL of the file's own bytes, the text part after it; `images: false`, or no entry for the model → plain string `content` with the image's alt text and no `image_url` in the request |
| `images_other_wires` (E356) | none (free) | NO MODEL — the same on the two other forms, with the scripted Ollama and Responses servers: an `ollama_backend` chat's image is the file's own bytes in the user message's `images`, its text the `content`; a `responses_backend` chat's is an `input_image` part with a `data:` URL, an `input_text` part after it; `images: false`, or no entry for the model → the text with the image's alt text and no image in the request |
The Responses expectations follow the proxy's contract (raw text, `reasoning_text`, a
cut ends `response.incomplete`, stateless, native tools refused).

E96 stays: it measures the third-party Responses endpoint itself, which no unit can reach. The raw wire decoding and the transport retries (formerly E127) are unit tests in the crates that own them (`fantastic-responses-backend`, `fantastic-ai` `tests_retries.rs`).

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
