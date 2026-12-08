# `summary_once` (E279) — a large reply's summary that says nothing is asked once (#960)

Free: no model. The vLLM mock with its thought channel plays the model of the kernel's own
`ai_chat.tools` chat over a `vllm_backend` provider, on the PACKAGED host of `RUNTIME`,
driven over `web_rest`.

The script: the chat reads a file over the fold size (a `file_bridge` `read`); its reply is a
large reply, summarised before its first send (#868). The mock answers the summary task
with thinking only (`Mock::task_answer`: the text is empty, as when a thinking model spends
its budget thinking). Then a plain `done`, a second message, and a second `done`.

Checks: one summary task in the whole run; no `keep` row with an empty summary; the
request after the summary folds the reply (no body) with no summary; each chat request
extends the one before it byte for byte. The checks are listed in `probe.rs`'s header.

```sh
# from the repo root
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E279_summary_once
```
