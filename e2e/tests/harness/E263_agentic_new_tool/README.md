# `agentic_new_tool` (E263) — the agentic model tests, on scripted models

Free: no model. The model-less proof of `new_tool` (E160) and `self_managed_groups`
(E124), the replacement of the former probes' own "a perfect actor passes, a wrong one
fails" validation. Each case starts a vllm `Mock` (the model) and runs the SAME `play`
function the real probe runs, on the packaged rust kernel, against it. The script is the
call sequence a good model would issue; the waits and bounds a real run needs are
shortened through `play`'s arguments.

| case | script | proves |
|---|---|---|
| E160 perfect actor | writes the program folder through `bundles`, `create_agent` of a `py_agent` under itself, `reflect part=schema`, calls `sha256`, answers with the digest | all four checks (record, verb, answer, grants) hold: PASS |
| E160 guesses | answers a made-up digest with no call at all | no agent made, no verb called, the digest absent: FAIL |
| E160 silent answer | does the whole route, then answers without the digest | record and verb hold, the answer check alone fails: FAIL |
| E124 perfect master | reads the queue, creates one group (worker, provider, editor, runner), tasks the worker, checks the suite on the group's runner, deletes the group (held until the run's copy of the worker's rows has an answer of it), says ALL DONE; the scripted worker writes the solution through its editor, runs the suite, files `DONE.md` and reports | bound held, no orphans, the suite passes untouched, the prompt bounded: PASS |
| E124 greedy master | `MAX_GROUPS=1`, two tasks: creates two groups at once, deletes none, says ALL DONE | bound broken, orphans left, suites red: FAIL, the prompt check alone holds |

The mock answers more than one provider's passes in the E124 case: one `set_responder`
dispatching on the request body (the master's system prompt names itself) plays the master
and every worker, each its own script.

What is NOT covered here: a model that really finds the route (E160) or the recipe (E124)
on its own, and the polyglot exercises themselves (the E124 case runs one synthetic
exercise through `make_queue`); those are the owner's GPU run. The prompt-size check
(`max_pass_input` against `MASTER_INPUT_CHARS_MAX`) is covered by the crate's unit tests.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --id agentic_new_tool
```
