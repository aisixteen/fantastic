# `thought_cache` (E300) — a thought folds and the provider's cache holds the prefix (#532)

Real model, Rust lane, `costs: passes`, the anthropic plug only (`only_backend: anthropic`).
One AI chat whose provider has adaptive thinking shown (`thinking_display: summarized`),
with the plug's caching (`ANTHROPIC_CACHING=provider_cache`, the default). Three short
messages, each driven to the end of its chain; the first asks for a worked answer, so the
model thinks. Once a pass is answered its thought folds to its marker in the next request;
the free twin is E151 T (`kernel/fold_more`): the marker, never the text, in the next
request, and `recall` by id gives the thought whole.

Scored from the store: each assistant row's `attributes.window` (`{prompt, cache_read,
cache_write}`, the provider's usage for the request that row answered), in row order:

- at least three requests, each reporting `cache_read` and `cache_write`;
- an answer before the last request holds a thought;
- every later request reads from the cache at least what the one before it read and wrote
  (`cache_read[i] >= cache_read[i-1] + cache_write[i-1]`): the bytes up to the earlier
  mark are unchanged after the thought folds, so none of that prefix is written again;
- `cache_read` grows from the first request to the last;
- no pass failed.

```sh
# from the repo root (paid: the owner's call)
BACKEND=anthropic CALL_FORM=xml FANTASTIC_AI_MODEL=<the model id> \
ANTHROPIC_ENDPOINT=https://api.anthropic.com/v1/messages ANTHROPIC_API_KEY=… \
  cargo run --manifest-path e2e/Cargo.toml --locked -- --id thought_cache --lanes 1
```
