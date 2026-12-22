# E17 · setup_ai — the configured AI agent, made from its records, answers

LIVE (`costs: live`): a scripted keyboard in a PTY (the shell's own rig), a shell built
with `--features vllm` (backend linked, nothing hardwired), and the operator's vLLM:
`VLLM_ENDPOINT`, `FANTASTIC_AI_MODEL`, the key (`VLLM_API_KEY` or `VLLM_API_KEY_FILE`)
and `VLLM_KV_OVERFLOW` come from the environment; nothing is guessed, the counts are read
from the server. The AI agent is records, as a user writes them (#1165): the chat
`vllm-1`, its provider `vllm-1_provider` and an env-backed key store `creds`, seeded
before the `answer` run. The key is read from the shell's environment and never printed.

    cargo run --manifest-path e2e/Cargo.toml --locked -- --id setup_ai --lanes 999

| run | proves |
|---|---|
| `init` | a store from the blueprint |
| `answer` | next start: `vllm-1` rehydrates from its records; the human asks a question whose one-word answer it does not hold; the answer is on screen and in a stored row |
| `recall` | a restart: boot is lazy, the agent's chat view opens on its rows (Conversation, Say) |
