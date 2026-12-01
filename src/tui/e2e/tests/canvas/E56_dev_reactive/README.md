# E56 `dev_reactive` (scripted)

The reactive check (`browser::dev_surface`) on a REFERENCE surface wired by hand: five py_agent panels — Controls (its renderer's Build / Run / Stop reach its own agent, which calls `dev` as itself; the other panels are told over the page bus), Build log / Run log (their programs watch `dev` and emit its lines to the renderer, filtered by job id), Status, App (an `<iframe src>` reloaded on Run). Each holds a `can` line on `dev`. No model: it proves the product carries the reactivity E55 asks an AI to build.

**PASS**: every check — build logged, running, app shown, stopped, rebuilt, app changed — without a page reload.
