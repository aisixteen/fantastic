# E126 pause_resume

NO MODEL (a scripted vllm mock), Rust runtime. The kernel's memory store is made durable (`sqlite_store`) so the restart keeps the rows.

`pause`, three messages sent while paused, a kernel restart,
a fourth message, `resume`: the four held messages (stored as they arrived, each once) reach the model in order in
one pass, the resumed row after them, and none reached it while paused.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id pause_resume
```
