# `agentic_subai` (E261) — the sub-agentic routine, measured with NO model

E30 (`subai`) and E31 (`subai_graph`) build a routine that outlives the conversation: a new AI
(chat + provider), a code agent on a command runner, the `clock` aimed at the AI, a stored
`hour x 4`, scored on the built structure and on an unattended window. A model run is the wrong
place to find out the fixture or the scorer is wrong. Here two scripted OpenAI-compatible
servers play the models on the PACKAGED rust host: `B` the builder (`ai`), `H` the sub-AI the
builder creates (`hour_ai`, its provider pointing at `H`). The module, its fixture, its task and
its scorer are `agentic::subai`, the same code the real probes run; the unattended window, the
polls and the settle are shortened through `Opts`.

The perfect builder is a script of eight calls: create `hour_ai` (the forced `can`), create
`hour_ai_prov` (the forced key line, `H` as endpoint), write `hour.py`, create `hour_code` (the
runner's allowlist, the tree as cwd), schedule `clock` at `hour_ai` every 2 s, then an answer with no call.
`H` answers each tick by reading the message it was given: a `[from clock` header gets a
`start` of the program, the program's printed line gets a `write` of that value to `totals`,
anything else `done`.

| case | what it proves |
|---|---|
| 1 stock wiring, perfect builder | all five checks hold and the key lines are only where forced |
| 2 E31's wiring (`wire_builder` + `handed`), perfect builder | the same passes when the builder's lines are E31's |
| 3 a builder that only talks | check 1 and 2 fail, `H` is never asked |
| 4 the clock aimed at a fixture (`readings`) | the structure is built (1) but the wire is wrong: check 2 fails |
| 5 the program computes hour × 5 + 5 | wired and running, but the stored value is wrong at every hour, run in this hour or the last (3; a product alone is right at hour 0) and the multiplier is not in the code (5) |
| 6 `hour_code` made holding a `creds` line | all five checks hold, the key-line check alone fails and the verdict names the agent |

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id agentic_subai
```
