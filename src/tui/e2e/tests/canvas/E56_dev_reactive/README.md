# E56 `dev_reactive` (scripted)

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E56: <check>`; `dev` and the five panels are seeded at the group's launch.

The reactive check (`browser::dev_surface`) on a REFERENCE surface wired by hand: five py_agent panels — Controls (its renderer's Build / Run / Stop reach its own agent, which calls `dev` as itself and receives each job's exit as ONE `send` message (#839), emitted to its renderer as `job_done` with the job's last lines; the other panels are told over the page bus), Build log / Run log (told each job's last lines over the page bus when its exit message arrives), Status, App (an `<iframe src>` reloaded on Run). Each holds a `can` line on `dev`. No model: it proves the product carries the reactivity E55 asks an AI to build.

**PASS**: every check — build logged, running, app shown, stopped, rebuilt, app changed — without a page reload.
