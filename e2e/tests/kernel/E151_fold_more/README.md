# `fold_more` (E151) — the rest of the fold cycle: a thought by id, other verbs, caching none, a person's fold (#556, #532, #868)

Free, Rust lane: no model. Scripted vllm plugs (`e2e/src/mocks/vllm.rs` `ThinkingVllmMock`, vLLM's
`reasoning_content` channel) play the model for four `ai_chat.tools` chats on the PACKAGED host,
each with its own `vllm_backend` provider, next to a `file_bridge` agent (`files`: an 80 kB
file and a folder of 350 files) and an `exec_bridge` agent (`ex`). `context_window` is 262144, so
every body (over 64,000 chars = AUTOFOLD_AT, under the inline cap) is delivered inline. Every
fold check asserts the machine's cycle: folded, with its summary, in the request that first
carries it, the marker in the next, the store row whole; a recall is a new row, never refolded.

- T (`provider_cache`): request 2 carries the read reply folded, with its summary; the model's first thought is the marker `<thought id="P" …/>` in the
  next request, on a user-side message only (map-once); a `recall` of P returns it whole; after the next answer the recall reply is never refolded and still carries the
  thought, and the store still holds it; across all five requests the messages up to the last cache mark are byte-equal in the
  next request and the message count never drops.
- V (`provider_cache`, the default): an `exec_bridge` `run` reply (500 lines, the verb's cap) and a `file_bridge`
  `list` reply (350 entries) are folded, with their summary, from their first send, `<folded id="ID" verb="{verb}"
  from="{agent}" …/>` in the next; recall by id gives them whole, the recall reply is never refolded, the store row stays whole. `history` is covered by a unit
  instead: its reply is a digest cut to what fits inline (about 25,000 tokens), so 16,000 tokens
  need about 450 rows; the rule is verb-blind (`fantastic-ai` `tests_autofold.rs`).
- N (`caching: none`): nothing folds, no `<folded`/`<thought` marker and no unfold call, no cache mark; the read reply and a recall
  reply stay whole in every later request, and no summary of them is asked for.
- U: the person's `context_fold` over the two rows of one pass (a given summary): a fold row, a
  `[fold ID · 2 refs · L1] "title"` line in place of them in the next request, a large read reply
  after it is folded, with its summary, from its first send, the folded rows stay in the store (`recall`, `history {fold}`).
  The free twin of the paid E72_user_fold.

Run (when the owner runs e2e): `--no-model --id fold_more`.
