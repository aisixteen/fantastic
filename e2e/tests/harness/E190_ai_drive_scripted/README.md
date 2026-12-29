# `ai_drive` (E190) — the model-side harness, measured with NO model

The drive loop every model test runs through (`connect`, `drive`, the chain's end, the caps, the
tripwires, a shared scenario's scoring) is itself code, and a model run is the wrong place to find
out it is wrong. Here a scripted OpenAI-compatible server (`e2e/src/ai/scripted.rs`) plays the
model of an AI chat on the PACKAGED rust host; every call goes through `web_rest`.

| case | what it proves |
|---|---|
| 1 | a `write` call then an answer with no call: two passes counted from the agent's rows, one distinct call, the file holds exactly the bytes, the chain's end is named (`CHAIN ENDED … the last answer held no call`), no trip, and the server saw no `/models` or `/metrics` probe |
| 2 | `MAX_PASSES`: a model that reads a new file every pass is cut at the cap |
| 3 | `NO_PROGRESS`: a model that repeats ONE call is cut after that many passes with no new distinct call |
| 4 | a failed pass (HTTP 500, no retry budget) is seen off the agent's own status events and cuts the run though no pass landed |
| 5 | scenarios, scored from the agents' own state (`user_actions` and `ledger` are this test's own data, in its folders of those names; the others are the shared ones of `../../scenario/`): `dialog` passes when the document is written and fails when the model only SAYS it was; `user_actions` (the chat's proposal to the person pressed twice through their leg, the desk sells once), `ledger` (one named dispense repeated is one coin), `deadletter` (the kernel's retry shows on the plant's tally), `compose` (the compute agent boots; no digest, no pass); a bundle no kernel has is a named skip |

Case 5b is the one that found a real hole: a scenario's `contains` was matched against the WHOLE
`read` reply, and a refusal echoes the run's random temp dir — a needle like `42` is in a hex dir
name about one run in twenty, so a model that wrote nothing passed. A document is now what its
lines say (`scenario::doc_text`).

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id ai_drive
```
