# E60 bundle_flow — the owner's python-agent workflow, a → f

A BUNDLE is code (`.fantastic/bundles/<name>/`); an AGENT is an instance naming it
(`reflect` and `docs` on the `kernel`). Checks, in order (each depends on the last):

| step | what | checks |
|---|---|---|
| a | an AI is on the canvas (the plug) | `ai_ready` |
| b | double-click → **python agent** | `bundle_made` (a new `bundles/py_*` folder with `agent.py`), `instance_made` (`py_*_1`), `view_shown` (a host-side frame drawn by the starter's renderer), `hello_works` (its `hello` answers through the kernel) |
| c | edit `agent.py`, then `renderer.js` | `logic_live` (the next hello answers the NEW greeting — the bundle reloaded), `view_live` (the frame redraws with the new renderer, no restart) |
| d | restart the host | `hydrated` (the instance comes back and answers) |
| e | copy the folder to `bundles/release_agent` and place an instance | `release_loaded`, `independent` (editing the working bundle leaves the release's answer alone) |
| f | ask the AI twice | `ai_updates_release` (the release answers the AI's new greeting, the working bundle untouched), `ai_overwrites_release` (the release now runs the working bundle's code) |
