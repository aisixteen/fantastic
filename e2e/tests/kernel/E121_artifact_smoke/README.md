# `artifact_smoke` (E121) — the packaged kernel boots and describes itself

Free: no model. The PACKAGED rust kernel (staged by `artifacts.stage`): a one-shot
`reflect` in an empty directory, then a booted kernel driven over `web_rest` —
`rest`'s root reflect carries no operator frame (`runtime`, `env`, `version`,
`peers`, `guid`), the operator's one-shots after the stop carry the documented
root keys and the twelve kernel verbs (`kernel reflect part=docs`), `rest` sees no
kernel verb at its `call: [reflect]` level, and `reflect rest bundles: "all"`
with one instance per listed kind under `rest` whose `reflect part=docs` gives a
oneliner for every verb (kinds that cannot be instantiated: `NO_INSTANCE`).
The kind set, each kind's docs verbs and schema field names are compared with a
constant expected list (it replaces the former comparison with a packaged python
reference kernel: #779). The checks are listed in `probe.rs`'s doc.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --only-free --id artifact_smoke
```
