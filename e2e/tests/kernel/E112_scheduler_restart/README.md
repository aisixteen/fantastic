# `scheduler_restart` (E112) — fires, bounded fires, schedules across a restart

Free: no model. The packaged rust host, every call over `web_rest`; a
`scheduler` (`sch`) fires AS ITSELF at the `slow` probe agent `tgt`, by one line
on the caller (`sch`'s `can: {tgt: {call: [work, sleep]}}`); `tgt` holds no line
and keeps no list of callers:

1. a 1 s schedule of `work` fires on its own — `history` holds the reply,
   `list` counts the runs;
2. `fire_timeout: 1` on `sleep 30`: `tick_now` comes back within the bound with a
   `timed_out` error; the same schedule on a 1 s cadence records `timed_out` while
   the 1 s `work` schedule keeps firing beside it;
3. a schedule of a verb `sch`'s line does not cover (`started`): `tick_now`
   reports the gate's `not_allowed` naming the verb (`'sch' holds no call 'started' on 'tgt'`), and history
   records it;
4. three rounds of 24 `schedule` calls at the same moment, beside the 24 `unschedule`
   calls of the round before and the 1 s schedule's own tick (#1316): every id answered is
   in `list`, no removed one is back; 5 finds the same in the stored file;
5. SIGTERM, boot the same directory: every schedule back with its target,
   payload, interval, fire_timeout and paused flag; run counts never go backwards;
   history from before the stop is kept; a schedule created just before the stop
   (never fired) fires after the boot; the 1 s one fires again; a paused one does
   not; the fire loop runs;
6. team #447: a 1 s schedule of `sleep 3` starts again only after the fire before it
   settled (the slots between are skipped); a check `sch`'s line does not cover (`started`)
   is in `history` with the `only_if` text and no result; a schedule paused while its 3 s
   check (a command on the exec agent `chk`) runs does not fire when the check says yes,
   and fires once resumed.

The parity `bundle_verbs` / `wire` families cover the verbs' replies and one fire;
this covers the bound and the restart.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id scheduler_restart --lanes 999
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/kernel/E112_scheduler_restart
```
