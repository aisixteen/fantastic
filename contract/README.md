# `contract/` — what the kernel claims, as DATA

A wire-visible property is decidable from outside, so it is stated once as data and
replayed by a runner, instead of being written as code.

```
contract/
  conformance/
    cases.json             C21: one envelope, many transports
                           (`fantastic-kernel/tests/c21_conformance.rs`)
  memory_store/
    cases.json             one answer from every memory store (ram, sqlite)
                           (`fantastic-sqlite-store/tests/contract.rs`)
```

The agentic scenarios (a DEPLOYABLE config plus the spec of what it must prove)
live beside their runner,
`src/lib/rust/crates/bundles/fantastic-static-loader/tests/agentic_corpus/{configs,specs}`;
the split and the steps DSL below are its format.

## The split: config vs spec

A **config** is a kernel document you could deploy. It describes a system and
says nothing about being tested. A **spec** names the config it runs against and
declares what must be true of it. Nothing test-shaped may leak into a config, and
nothing system-shaped into a spec; both files are parsed strictly, and an unknown
key in either is an error naming the file it was found in.

## The steps DSL

A spec's `expect.steps` is an ORDERED list. Order is the point: a flat table can
state a verdict but never a CAUSE (grant a line, watch the call pass; revoke it,
watch it refused).

| verb | meaning |
|---|---|
| `reach {from,to,send}` | send AS an agent — GATED. The only evidence about reach. The runner stands in for that agent's handler: identity comes only from dispatch, so the send is made where the agent's own code would make it (the dispatch identity). |
| `operator {to,send,id?}` | send with operator authority — setup, and side-effect reads. Also the only way to ask about EXISTENCE, since target resolution runs before the gate. `id` rides on the batch item, beside `payload`. |
| `grant`/`revoke {agent,to,line?}` | sugar over an operator `update_agent` of the agent's `can`: `grant` writes the line on target `to` (default `{call: ["*"]}`), `revoke` removes it. |
| `reboot {}` | persist + rehydrate |
| `assert_tree {same_as: before_reboot, disk: true}` | the dehydrated shape |
| `start` / `await_task` / `collect` | fire a send WITHOUT awaiting it, wait for it in `ps`, then await and assert its Outcome. The cancel rows need a dispatch that is still running. |

`expect` matchers: `allow`, `reason`, `status`, `contains`, `mentions` / `absent` (a string anywhere / nowhere in the reply, bytes read as utf-8),
`not_contains`, `error_contains`. Paths in `contains` are dotted with `*` for
"any element": `files.*.name`.

`$name.field` references a value an earlier step bound — a `start` binds its
task, so a later `cancel` can name the pid the kernel minted.

A step may carry `because: <label>`, the property it pins; the runner counts them.

## Two phases per scenario

- **CORE** (PC-1…PC-5) — the price of being a config at all: the
  hydration verdict on the loud channel, the running tree against the declared
  shape *both directions*, a reach to walk, the roster closed after boot, and a
  reboot that rehydrates identically. A spec never lists these.
- **STEPS** — the scenario's own sequence, where cause lives.

Core runs first, reboot included, so the steps execute against a kernel that has
been persisted and rehydrated rather than merely built — and so a scenario that
deletes an agent cannot make PC-4 fail for the right reason at the wrong target.

`$root` in a config or spec means the root, `kernel_state`; the target `kernel` is
the alias that resolves to it.
