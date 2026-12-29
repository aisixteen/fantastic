# `exec_jobs` (E115) — exec_bridge jobs over REST

Free: no model. The kernel's own `exec_bridge` on the packaged host of `RUNTIME`,
every call over `web_rest`, the agent's events (`job_done`) watched over the `ws` face.

What it proves (details in `probe.rs`'s header):

- an allow-listed line runs as a job; an unmatched line is refused `unauthorized` and
  starts nothing; a record (seeded on disk) whose only pattern is a broken regex
  permits nothing; `update_agent` refuses a broken regex and leaves the list as it was;
- `start` acks at once with the job id and `running` (#839); the end reads from
  `status` and `job_done`, and a `job_started` event names the job while it runs;
- `job_done` is exactly `{type, job_id, exit_code, ok, lines, last_line}` — no
  stdout/stderr — for a clean and a failing exit; a PTY job's is `{type, job_id, exit_code, ok}`;
- `tail`/`grep` over a job that printed 20000 lines (~660 KB): the ring keeps the newest
  256 KiB (line bytes + 1 each), `dropped`/`printed`/`scanned` count exactly, the oldest
  kept line is found and the newest dropped one is not; `stream` filters stdout/stderr;
- a PTY job: `write` reaches it, `tail`/`output` read it, `status` carries cols/rows;
- a viewer that leaves: a PTY job paused by the output a watching socket never acked reads on
  to its end once that socket closes, while another watch stays (#1317);
- kernel `cancel task_id=<job_id>`: `ps` listed the job, the OS process dies, the row
  settles `stopped` and leaves `ps`;
- `status` shape for one job (with `cwd`) and for the summary (every job, `{job_id, status, exit_code, started_at, pty}`); a string
  `job_id` is `bad_arg`, an unknown one `not_found`;
- a program agent (#935): its program is the one job in its exec agent's list and answers a
  call; stopped, its process and job are gone and a call says so; a command its exec agent
  does not allow is told and starts nothing; a host stop leaves no program process, and after a restart
  the program runs again as one job.

```sh
# from the repo root
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id exec_jobs --lanes 3
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E115_exec_jobs
```
