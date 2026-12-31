# E56 `dev_reactive` (scripted)

Runs as a case of E155's group (#925): `E155_store_view/probe.rs` runs `case.rs` here. Its checks are named `E56: <check>`; `dev` and the five panels are seeded at the group's launch.

The reactive check (`browser::dev_surface`) on a REFERENCE surface wired by hand: five py_agent panels — Controls (its renderer's Build / Run / Stop reach its own agent, whose program calls `dev` as its exec agent and watches it: each `job_done` event is emitted to its renderer with the job's last lines; the other panels are told over the page bus), Build log / Run log (told each job's last lines over the page bus when it ends), Status, App (an `<iframe src>` reloaded on Run). Each holds a `can` line on `dev`. No model: it proves the product carries the reactivity E55 asks an AI to build.

Then a panel made before the exec agent and the file agent it goes through (#1325): its cell says what it waits for, and it draws its view once the page has made its file agent.

**PASS**: every check — build logged, running, app shown, stopped, rebuilt, app changed — without a page reload.
