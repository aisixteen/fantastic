# E17 · setup_ai — the set-up page writes an ai agent, and it answers

LIVE (`costs: live`): a scripted keyboard in a PTY (the shell's own rig), a shell built
with `--features vllm` (backend linked, nothing hardwired), and the operator's vLLM:
`VLLM_ENDPOINT`, `FANTASTIC_AI_MODEL`, the key (`VLLM_API_KEY` or `VLLM_API_KEY_FILE`),
`CTX`, `MAX_TOKENS`, `VLLM_KV_SLOTS` and `VLLM_KV_OVERFLOW` all come from the environment;
nothing is guessed. The key is typed into the page and never printed.

    cargo run --manifest-path e2e/Cargo.toml --locked -- --id setup_ai --lanes 999

| run | proves |
|---|---|
| `init` | a store from the blueprint |
| `write` | `+ add an ai agent` → the wizard: page 1 → vllm → page 2: the URL, the model, a pasted key (kept plain in the throwaway home), kv_overflow, the advanced budget fields → CREATE & OPEN CHAT → `vllm-1` made and selected, its saved set-up and the agent's record on disk, the stored key the configured one |
| `answer` | next start: `vllm-1` rehydrates; the human asks for one word, `DELTA`, and it is on screen; the transcript rows grew |
| `recall` | a restart: boot is lazy, the agent's chat view opens on its rows (Conversation, Say) |
