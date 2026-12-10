# `fold_cache` (E149) — the fold cycle under `caching: provider_cache`: folds with their summary, recall, grep, cache marks (#556, #868)

Free: no model. A scripted server plays the model for two AI agents on the PACKAGED rust
host, next to a `file_bridge` agent (`files`, an 80 kB file whose line 50 holds a word
found nowhere else) and a `py_agent` `bigdoc_1`
(its program written by the probe at runtime, its settings on its own record) whose verb doc is about 70,000 chars, over
AUTOFOLD_AT (16000 tokens = 64,000 chars). `context_window` is 262144, so both bodies are
delivered inline. The AIs reach `files`, `memory` and `bigdoc_1` by their own `can` lines;
only the marked chat's provider holds `get` on `creds`.

Plugs: the cycle (`caching: provider_cache`) runs on `ai_chat` over an `anthropic_backend`
provider and the Anthropic mock (`e2e/src/mocks/anthropic.rs`); the second chat (`ai_a`,
caching none) runs on a scripted vllm plug.

- A0: `ai_a`, holding no line on `creds`, reads the key: the reply is the unknown answer
  (`no agent 'creds'`, no side, no hint, no ids) and never the key.
- B1a: a `read` of the big file is folded, with its summary, in the request that first
  carries it (no body); the store holds it whole.
- B1b: the next request holds the tag line and the default marker `<folded id="B"
  verb="read" from="files" tokens="N" …/> unfold: …`, not the body; a `reflect bigdoc_1 part=docs tier=detailed` is whole in its pass.
- B2: the reflect reply stays whole (a reflect never folds: whole state, superseded
  instead); `recall` by its row id D gives the body back whole.
- B3: the recall reply is never refolded (the reflect reply and the recall reply both
  carry the body); the store row D is still whole; `grep` for the word found only inside
  the folded read body returns the hit (`L050 …`), and that body is still folded in view.
- B4: every anchor is byte-identical in every later request (no byte of a sent
  request changes, #868); every request carries the cache mark (the anthropic wire: `cache_control`
  ephemeral on the last block of a row, and on the system block), on its last message.

Shape sources. Rust: `fantastic-ai/src/machine.rs` (the machine's rules), `tests_machine.rs`
(the byte-for-byte property), `caching.rs` (`mark`), `retrieval.rs` (grep), `verbs.rs`; vllm
plug `fantastic-vllm-backend/src/lib.rs`.

```sh
# from the repo root
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id fold_cache --lanes 2
```
