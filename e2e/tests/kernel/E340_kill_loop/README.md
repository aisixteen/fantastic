# `kill_loop` (E340) — kill -9 at random points, a clean boot every time (#1153)

Free: no model. A local OpenAI-compatible server (`e2e/src/mocks/vllm.rs`) plays the model
of one `ai_chat` agent over a `vllm_backend` provider on the PACKAGED rust host, driven
over `web_rest`. An `exec_bridge` agent `ex` runs a short job. The kernel's memory store
(its ledger and the chat's rows) is a `sqlite_store` (`stores/memory.db`).

The probe runs `LIVES` lives on one folder. In each life the chat is sent one job (it
runs a `print` on `ex` and answers with what it printed), and the kernel's process group
is KILLED (SIGKILL: no hook, no drain) at one of five points of that job: right after the
send's ack, when the job's request reaches the model, when the run's reply reaches the
model, when the model's answer is served, or once everything is stored. The points are
shuffled per round from a seed the probe prints, so every point is hit and the order
changes from run to run. Each wait is an event (the mock's request or answer, the
flusher's marker), never a beat.

After each kill a new kernel boots on the same folder. Checks, every life: the boot is
clean (the kernel comes up, the store says durable, no staged `*.tmp.*` record is left);
every row the store held just before the kill is back with the same content; no
`(owner, id)` is stored twice; the job's message is stored at most once; no execution has
two settles; every call of the earlier life has its settle (a call the kill cut is
outcome unknown). The checks are listed in `probe.rs`'s header.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id kill_loop
```
