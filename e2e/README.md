# `e2e/` — the live suite

Tests that spend **real model passes**. Nothing that spends a pass runs
automatically and nothing should: no `cargo test` collection, no `npm test`, and CI runs
only the FREE tests (`costs: free`, no model — `--no-model`, on Linux,
macOS and Windows; see `.github/workflows/build.yml`). The paid ones exist to answer
one question a unit test cannot — *can a model, given only this substrate's own
self-description, actually use it?*

```
e2e/
  Cargo.toml, src/      the Rust harness (#779): the launcher `fantastic-e2e` and its lib
                        (kernel host, ws/REST, mocks, fixtures, AI drive loop, MCP,
                        TUI, CDP) — DESIGN.md
  backends/             THE PLUG's data: `sampling.default.json` (the plug itself is `src/ai/backends.rs`)
  tests/<group>/<id>/   one folder per test
  runs/<stamp>/         per-test logs (gitignored — they carry model output)
  in-container.sh       a run in a rootless podman container — "In a container" below
```

## One test, one folder

Every test owns its directory, and every directory has the same shape:

| file | what it is |
|---|---|
| `README.md` | what this test proves, and how to run it alone |
| `kernel.yaml` | the agent roster it builds — **checked against the probe's declared roster before every run** |
| `test.yaml` | limits and knobs; backend-agnostic by construction; `runner: probe.rs` |
| `probe.rs` | the runner, compiled into the Rust launcher by its directory — [`DESIGN.md`](DESIGN.md) |

Adding a test is adding a directory. There is no central list to forget.

There is ONE launcher, the Rust `fantastic-e2e` (#779, #822), and every test declares
`runner: probe.rs` (the launcher refuses anything else):

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- [flags]
```

Flags: `--group`, `--id`, `--no-model`, `--lanes`, `--shard i/n`; the environment:
`BACKEND`, the plug variables below. Each run writes `runs/<stamp>/`
(verdict lines and `SUMMARY.txt`). Run one launcher at a time on a machine: it stops
stray kernels it finds.

## The two axes: what is measured vs. what answers

This separation is the whole design, and it is worth being blunt about why.

**`tests/` never names a model, an endpoint, a key, or a backend.** It says what
to measure and how long to allow. **`backends/` names nothing about a test.** It
says which model, reached how, and what that plug needs before it can run.

There is no `if BACKEND == …: … elif …` inside a probe: branches like that drift
independently (a probe that never reads its endpoint variable dies on a 401 while
its siblings run fine against the same server). That class of bug is unwritable.

The same property makes results comparable. Run `agentic/plan` against a hosted
frontier model and against a local 12B and the only thing that differed is the
plug.

## Groups

| group | what lives there |
|---|---|
| `agentic/` | a model doing real work in the substrate — building a program, planning posture, learning a deep agent's verbs from `docs` |
| `agentic_advanced/` | the hard end: structures that OUTLIVE the conversation — durable sub-agents, wired graphs, A/B on whether naming the graph changes its shape, a master that runs its own worker groups within a bound (`self_managed_groups`, E124), and pause/resume across a restart (`pause_resume`, E126; free, no model) |
| `coding/` | the coder organs, model-driven — file edits, search, git, tests, cancel, job mail, peer review, gated writes — and the context protocol over long runs (folds, recall, restarts, `context_clear`), plus exec_bridge monitors |
| `memory/` | what survives compaction and restarts in the memory store; the free ones (the line-summary folds) need no model; `unfold` (E168) is the model-driven one: a folded reply is unfolded by `recall` |
| `scenario/` | shared scenarios as DATA (`scenario.yaml`), one runner per runtime over `web_rest` — dialog, compose, and a kernel contract measured *through* a model (dead letters); plus scripted runs of the CLI's MCP leg, shell and canvas |
| `backends/` | the inference plug itself — the Responses wire measured raw (`wire_responses`) and the provider contract ai_core relies on, through a live agent (`provider_contract`, any `BACKEND`) |
| `kernel/` | the kernel's own contracts on every host runtime, NO model (`costs: free`) — reboot continuity, drain and the pid lock, the scheduler across a restart, an AI chain in flight across a kernel kill (`chain_restart`, E159), secret marks, the call gate, exec jobs, the file clamp, meta bundles, kernel-to-kernel bridges and a stub relay, a scripted AI on a mock backend, load (`kernel_load`), the packaged artifact's smoke |
| `connectors/` | an outside service as an agent, NO model — a scripted fake of the service, the kernel's connector on every host runtime over `web_rest`, what crosses the wire (`mcp_client`: tools → verbs, every result mapping, the key on every request) |

The top level is by *kind*, deliberately: not every future test type is an LLM
test, and a non-LLM group should not have to pretend to be one.

## Running it

Against a vLLM server, `BACKEND=vllm` names the server and the
KV-cache table's policy — all required, nothing guessed:

```sh
BACKEND=vllm \
VLLM_ENDPOINT=http://127.0.0.1:18000/v1 \
FANTASTIC_AI_MODEL=qwen3.8-27b \
VLLM_KV_SLOTS=7 VLLM_KV_OVERFLOW=evict \
cargo run --manifest-path e2e/Cargo.toml --locked -- --lanes 1
```

It sends the repetition knobs in `sampling.default.json` as record fields and leaves
the thinking budget to the backend's own per-call rule. A door in front of the
server that wants a key: export `VLLM_API_KEY` and the plug names the `vllm` ref (the
store reads the variable); unset, the record names no `credentials` and no header goes
out. For the shared GPU the URL is the shared deployment's HTTPS door, with its
own key (recipe: `tmp/vllm_backend.md`); keep lanes at 1–2 there — its run slots are
shared with production.

The OpenAI Responses wire is `BACKEND=responses` with `RESPONSES_ENDPOINT` (the full
`…/v1/responses` URL) and `OPENAI_API_KEY`; a local ollama is `BACKEND=ollama`.

### Anthropic (the Messages API)

`BACKEND=anthropic` runs the passes tier against the Anthropic Messages API, with no
GPU. Nothing is guessed: name the full `…/v1/messages` URL, the model, and the key the
store reads:

```sh
BACKEND=anthropic \
ANTHROPIC_ENDPOINT=https://api.anthropic.com/v1/messages \
ANTHROPIC_API_KEY=… \
FANTASTIC_AI_MODEL=<the model id> \
ANTHROPIC_CACHING=provider_cache \
ANTHROPIC_PRICE_INPUT_PER_MTOK=<USD per MTok in> \
ANTHROPIC_PRICE_OUTPUT_PER_MTOK=<USD per MTok out> \
cargo run --manifest-path e2e/Cargo.toml --locked -- --group agentic --lanes 1
```

- `ANTHROPIC_CACHING` is `none` or `provider_cache` (default
  `provider_cache`, so a long run reuses its prompt prefix).
- The two prices are optional, but without them the report has no cost column. Add
  `ANTHROPIC_PRICE_CACHE_READ_PER_MTOK`, `ANTHROPIC_PRICE_CACHE_WRITE_PER_MTOK` and,
  for a model with a long-context tier, `ANTHROPIC_LONG_CONTEXT_THRESHOLD_TOKENS` with
  `ANTHROPIC_PRICE_INPUT_LONG_PER_MTOK` / `ANTHROPIC_PRICE_OUTPUT_LONG_PER_MTOK`.
- `MAX_TOKENS` overrides the output cap (default 32000 in `src/ai/backends.rs`).
- `CALL_FORM` (`json` | `xml`) is the call form of every chat a run makes, on any plug (#1149); unset, json.
- `REPEAT_CHECK` (JSON) is the repeat check of every chat a run makes (#1192), e.g. `{"all_models": {}}`; unset, off. A chat its model creates of its own kind carries it on.
- Nothing sits between the product and the model: tokens, cache hits and cost are the
  provider's own `usage`, which a driven test prints in its log (`· usage` lines). The run ends
  with one table of them: per paid test the requests, the input tokens (uncached, read from the
  cache, written to it), the hit rate, the output tokens and, where the model has a price, the
  cost; then the total.
- Each AI chat's `last_system_block.txt` (the system block of its last request, #942) is copied
  into `system_blocks/<test tree>/<its path>` in the run dir before the test's tree is removed.
  Audit only.
- The rows an agentic or coding test's store still holds when its kernel is about to stop are
  kept whole, one JSON row a line, in `conversations/<test tree>/<agent>.jsonl` in the run dir.
  Deleting an agent purges its rows, so one deleted during the test has no file, except in
  `self_managed_groups` and `multisubai_build`: their loops also write the files while the
  agents live, and a deleted agent's file ends at the last such write (what it wrote between
  that and the delete is lost). An id used again in one test keeps only its last agent's rows.
  Audit only.
- The key is read by the `creds` store under the ref `anthropic`, bound to the host of
  `ANTHROPIC_ENDPOINT`; the record names `credentials: {store: creds, ref: anthropic}`
  and never the value.

### Measured cost of one full run

> **PLACEHOLDER — not measured yet.** Fill this in from one paid smoke run on the
> maintainer's key: run one `agentic/` test with `BACKEND=anthropic`, then read the usage
> table the run ends with (the provider's own count), and record the model, the test, the tokens
> and the dollars here.

| model | test | requests | prompt tokens | completion tokens | USD |
|---|---|---|---|---|---|
| _TBD_ | _TBD_ | _TBD_ | _TBD_ | _TBD_ | _TBD_ |

**Keys never reach a backend from the environment.** Every e2e kernel carries a
`creds` credential_store with the `env` backend (`src/fixtures`): the key
variable you export is read BY THE STORE, one ref per keyed plug (`responses`,
`vllm`, `anthropic`) bound to that plug's endpoint host, and every keyed AI record names
`credentials: {store: creds, ref: <plug>}`. The root holds a heritable `get` grant
on the store, so an agent a MODEL creates reads its key the same way.

| flag | effect |
|---|---|
| `--lanes N` | how many run at once |
| `--group agentic` | one group |
| `--id plan` | one test (repeatable). A test that runs its scenarios as one group (one launch, `group::run`) is the unit of a launch: `--id <scenario>` runs the group that lists the scenario under `cases:` in its `test.yaml`, all of its scenarios |
| `--free` / `--no-model` | include / run only the self-tests, which cost no passes |
| `--list` | show what would run, run nothing |
| `--budget TEST/RUN` | a run with a model ends itself (#1284): past these tokens (input and output together, `k` and `M` allowed, as `3M/20M`) of one test or of the run, or when a chat, after its first two requests, reads nothing from the cache twice in a row or under half of its input. A request right after a fold, a recall, a clear or a compaction does not count. The report names the test, the rule and the numbers. Without the flag nothing stops |

**Lanes are somebody else's latency.** The GPU behind the endpoint holds a fixed
number of sequences and production traffic shares it. `--lanes` is a promise
about that, not a throughput dial.

## Build or use built

By default a run builds what it tests from source (`E2E_PROFILE`, `debug` unless
set): each kernel through `scripts/build/<runtime>.sh`, the CLI with cargo.
`E2E_ARTIFACTS=<dir>` makes it build nothing and test the binaries in `<dir>`
instead — what `fantastic-e2e build --out <dir> [--profile debug|release] [--target <triple>]`
writes: the kernel tarball with the probe switches (`fantastic-rust-<profile>.tar.gz`), the
`fantastic` CLI a release ships, `fantastic-debug` and `fantastic-release` (the CLI in both
profiles, whatever `--profile` says, for the browser tests on the page's debug hook), its PTY rig `screenshot`, the `embedder` example, and one
`fantastic-tui-<features|none>` shell
per feature set a tui scenario names. CI builds them once per OS and runs the free suite
on exactly those:

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- build --out /tmp/e2e-art --profile release
E2E_ARTIFACTS=/tmp/e2e-art E2E_PROFILE=release cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model
```

Another repo's harness (`Kernel::Product`) takes its own program the same way: with
`E2E_ARTIFACTS` it builds nothing and runs the file of that program's name in `<dir>`, and refuses
to run without it.

The kernels are staged under `e2e/dist/` with the `scenario-probes` feature (the
probe bundles such as `user_probe.tools` live only there), and a stamp newer than the
sources skips restaging. A kernel built by hand (`scripts/build/rust.sh` without that
feature) and left there fails every probe-bundle test with "not installed in this
kernel": delete `e2e/dist` and the next run restages.

## In a container

`e2e/in-container.sh` starts the built program in a rootless podman container (#1286), so a
test, and a model that drives one, sees neither this machine's home folder, nor its other files,
nor the sources of the tests. It needs Linux, an ordinary user and podman 4 or later. It builds
and downloads nothing, so build first. CI runs the free tests on Linux this way (#837). By hand:

```sh
cargo build --manifest-path e2e/Cargo.toml --locked
e2e/target/debug/fantastic-e2e build --out /tmp/e2e-art --profile debug
E2E_ARTIFACTS=/tmp/e2e-art e2e/in-container.sh --no-model
```

The arguments are the launcher's own and go on as they are; a run with a model names its plug in
the environment as above. The exit code is the program's (2: the script refused, and says why).
Ctrl-C stops the tests, then the container. The run's folder is `runs/container-<stamp>/`:
`e2e/<stamp>/` holds the logs and `SUMMARY.txt`, `canvas/` the browser tests' files. A path the
program prints under `e2e/runs/` is the one inside the container.

### What the container holds

There is no image: the root is made for the run, from this machine.

| in the container | what it is | why |
|---|---|---|
| `/` | a new folder, read-only | nothing of this machine is in it by default |
| `/usr`, `/opt` | this machine's, read-only | Chrome, Python, git and the libraries; `/bin`, `/lib` and the like follow the machine |
| `/etc` | a copy of the names listed in the script | the loader, TLS, fonts, `alternatives`. No shadow file, ssh key or sudoers; its `passwd` has three entries |
| `/home/e2e` (`HOME`), `/tmp` | in memory | gone with the container |
| `/fantastic-e2e`, `/artifacts` | the program (the newer of the debug and release build) and `E2E_ARTIFACTS`, read-only | what is run |
| the repo's own path | a read-only copy of what the program reads at run time | it looks for its files where it was built |
| `e2e/runs`, `src/tui/e2e/runs` there | the run's folder | the only place of this machine that can be written |
| `e2e/dist`, `src/target` there | in memory | the kernel is unpacked in the one, a lock file is in the other |

The copy holds each test's `test.yaml`, `kernel.yaml` and `scenario.yaml` (also one in a folder of
the test: E190's two), `scenarios/`,
`ui_registry.yaml`, `backends/*.json`, and the few product files a probe loads. In the three
yamls of a test the comment lines are left out and the `title` is the test's `id`
(`in-container.awk`), so they do not say in words what is checked; a scenario's `task`, `expect`
and `script` are there, because the runner reads them from it. The copy has no
`probe.rs`, no `case.rs`, no test's README and no `.git`. Two paid tests also read a third-party
checkout under `tmp/repos/`, mounted when it is there. A probe that starts to read another file of
the repo needs it added to the script.

The user inside has your own id, so the run's files are yours. SELinux labels are off for the
container, because this machine's `/usr` must not be relabelled.

### Its environment

Only the variables listed in the script are passed: the plug's (`BACKEND`, the model, endpoint,
key, caching and price variables above), `E2E_PROFILE`, `LANES`, `E2E_CHROME_LANES`, `CHROME`,
`E2E_TUI_FRAMES`, and the settings single tests read (`MAX_GROUPS`, `EXERCISES`, `LOAD_N`, …). They are passed by
name, so a key is on no command line and in no output; podman keeps it in its own storage, under
your user, until the container is removed. Proxy variables are not passed. `HOME`, `PATH`,
`LANG`, `SHELL` and `E2E_ARTIFACTS` are the container's own.

- **The model key** is in the program's environment, and so in each kernel's. An agent that a
  model drives is seeded with the names it needs (`inherit_env: ["PATH", "HOME"]`), never with
  `["*"]`. One that a model makes gets the same two: the model's `create` line names its bundles
  and forces the field. A unit in `src/suite.rs` reads the sources for both.
- **A model server** has to be reachable from the container, whose `127.0.0.1` is its own: a
  server that listens only on this machine's loopback is not reached.
- **`VLLM_API_KEY_FILE`** names a file the container does not have: use `VLLM_API_KEY`.
- **`E2E_TUI_FRAMES`** (a folder to keep the shell's frames in) has to be under the repo's
  `e2e/runs/`, the one place that can be written: the frames are then in the run's folder, under
  `e2e/`.
- **A tool outside `/usr` and `/opt`** is not there: `CHROME` has to name a file below them, and
  the coding tests need `pytest` in the system's Python.

### What cannot run in it

These skip, by name:

- `container_bridge` starts containers itself, and podman inside finds no image.
- `real_relay` needs the relay program `RELAYD` names, which is not passed.
- `repo_map` and `self_managed_groups`, when their checkout is not under `tmp/repos/`: nothing
  can be fetched into the read-only copy. A run outside the container fetches it.

Artifacts built before `fantastic-debug` and `fantastic-release` were among them have to be built
again: without the two, the tests on the page's debug hook build a CLI from source, and FAIL here.

`--rerun-changed` needs `.git`, and the program's subcommands (`build`, `gym`, `app-e2e`, the CI
checks) need the source: run them outside too.

## No guessed defaults

`BACKEND` and `FANTASTIC_AI_MODEL` are required and never inferred. This is the
same rule the kernel holds itself to, for the same reason: a guessed default is
how a run ends up measuring something other than what you meant, and here that
mistake also costs real passes to discover.

## A model per agent

`FANTASTIC_AI_MODEL` is the default model for every AI a probe creates.
`FANTASTIC_AI_MODEL_<ID>` (the agent's id upper-cased, any non-alphanumeric character
becoming `_`, so `ai_rev` reads `FANTASTIC_AI_MODEL_AI_REV`) overrides the default for that
agent only; an agent with no override, or an empty one, gets the default, and an unset
`FANTASTIC_AI_MODEL` is still refused. Every other record field (endpoint, key reference,
caching, output cap) is the same for every agent. `self_managed_groups` (E124: the master
`ai`, its workers `g<k>_worker`) and `peer_review` (E48: the coder `ai`, the reviewer
`ai_rev`) print the resulting id -> model pairs in their log header
(`Backend::models_used`), so a result says which model each agent ran:

```sh
# one model for every agent
BACKEND=anthropic FANTASTIC_AI_MODEL=<model> ...

# E124: the master on its own model, the workers on the default
BACKEND=anthropic FANTASTIC_AI_MODEL=<haiku> FANTASTIC_AI_MODEL_AI=<sonnet> ...

# E124: both named (every worker's id is `g<k>_worker` to the harness)
BACKEND=anthropic FANTASTIC_AI_MODEL=<haiku> \
  FANTASTIC_AI_MODEL_AI=<sonnet> FANTASTIC_AI_MODEL_G_K__WORKER=<haiku> ...

# E48: a Haiku coder and a Sonnet reviewer
BACKEND=anthropic FANTASTIC_AI_MODEL=<haiku> FANTASTIC_AI_MODEL_AI_REV=<sonnet> ...
```

The model names are the operator's to give; none is guessed. The rule is unit-tested
without a model in the crate (`cargo test --manifest-path e2e/Cargo.toml`).

## Reading a result

Probes print a human verdict line *and* a machine one — `E2E-VERDICT: PASS|FAIL`.
The launcher reads only the machine line. A probe that prints neither is reported
`no verdict`, never guessed into a pass: "the probe never said" and "the probe
said no" are different facts, and collapsing them invents a result.

Every run keeps its full transcripts under `runs/<stamp>/`. These cost passes —
re-running to look again is not free.

## Thinking, and its budget

Reasoning models think here and that is the intended mode — the vllm provider
reads **both** channels, wrapping `reasoning_content` deltas in `<think>…</think>`
and streaming them beside the answer. Nothing in this suite turns thinking off.

How much a model thinks is the chat's `effort` (`low|medium|high|max`, #965), never
defaulted here; each provider maps it (ollama: `think`).

What does need attention is the **budget**. A reasoning model can spend an entire
turn thinking and come back cut at `max_tokens` — thought present, answer empty.
That is a budget problem wearing a model failure's clothes. `max_tokens` is ONE
constant for every test (`suite::THINK_BUDGET`); `MAX_TOKENS=…` overrides it for
one deliberate run. Every pass is also capped in its thinking: half its `max_tokens`
(#782, #860; 32768 at the suite's 65536); a chat with no `max_tokens` has no cap. How
much it thinks is the chat's `effort` (#965).
