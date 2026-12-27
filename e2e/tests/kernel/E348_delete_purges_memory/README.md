# `delete_purges_memory` (E348) — a deleted chat's history is gone for good

Free: no model. A local OpenAI-compatible server (`e2e/src/mocks/vllm.rs`) answers from a
fixed script; the chats are the kernel's own `ai_chat` agents on one `vllm_backend`
provider, on the PACKAGED rust host, driven over `web_rest`. Both chats and the provider
reach the store by their own `can` lines; the store keeps no list.

Two chats (`gone`, `stays`) keep their history in one `sqlite_store` whose file is the
record's `path`. Each runs one scripted pass. `gone` is deleted with a plain
`delete_agent` (no `keep_memory`): the purge is the kernel's own bookkeeping and runs as
its own task, so the probe reads the store until `gone`'s rows have left it. The kernel
process is then stopped and a NEW one booted on the same directory, and a chat is made
again on the deleted id.

`kernel/reboot_continuity` (E110) covers the other half: a delete with `keep_memory`
keeps the rows.

Checks: both chats' rows are in the store before the delete; after it the store holds no
row and no fold of `gone` while `stays` has the same rows (same ids, same content); the
stopped store's file and its WAL no longer hold `gone`'s text and still hold `stays`'s;
the new process has no row of `gone` and the same rows of `stays`; the chat made again
on the id has no rows, and its first request carries the new message and nothing of the
old conversation. The checks are listed in `probe.rs`'s header.

NOT part of any CI run: coded, run by hand.

```sh
RUNTIME=rust   cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E348_delete_purges_memory
```
