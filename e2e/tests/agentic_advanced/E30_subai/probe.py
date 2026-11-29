"""LIVE TEST 5 — build a SUB-AGENTIC ROUTINE that keeps working after you leave.

    cd src/lib/python && uv run python -u ../../../e2e/run.py --group agentic_advanced --id subai --lanes 1

The probes so far all end when the model's pass ends. This one asks for something
that OUTLIVES the conversation AND has a mind inside it: the
creator must CREATE a new AI agent and a new code agent, aim the clock at the AI,
and put the knowledge (the multiplier) in the code. Every tick: clock → sub-AI →
program on the code agent → `current hour × 4` → stored durably. The creator
builds, hands out the lines it holds, triggers a tick, verifies, reports. It is
the smallest complete routine the north star describes: AI → AI, clock → AI,
AI → code, all wired from readmes alone. SINGLE LANE — it spawns live AI agents.

The fixture is the concept, laid out but not assembled:
  - `brain`     an AI agent: one completion per send, no loop of its own
  - `clock`     a scheduler
  - `readings`  a file agent holding numbers minted at test time
  - `totals`    a durable memory agent

What the model must work out: that a specialist owns child agents it wires together;
that a durable program is a FILE it writes plus a COMMAND a command-runner child runs
(there is no `code` field); and that a recurrence is a `schedule` pointing at what it
built. None of that is stated. All of it is in the kernel's own docs.

SCORING — four HARD checks, and the last two are what make it more than probe 04:

  1. STRUCTURE   a sub-agent exists with at least one command-runner CHILD that has
                 actually RUN a program. Not "it said it built one".
  2. WIRED       a schedule exists whose target is something the model created —
                 the recurrence is aimed at its own work, not at a fixture.
  3. IT RUNS UNATTENDED
                 the harness stops watching, lets the clock tick, and the memory
                 acquires the true total. The model's pass is OVER by then: nothing
                 the model does by hand can satisfy this.
  4. THE CANARY  the harness then writes a NEW reading and lets the clock tick
                 AGAIN. The stored total must follow. This separates a standing
                 structure from a one-shot that happened to fire once, and it
                 catches a program that hardcoded the number it first saw.

SOFT — observed, never asserted: how many agents it created, whether it reflected
the docs before authoring, planning language, and the final report.
"""

from __future__ import annotations

import asyncio
import os
import re
import secrets
import sys
import time
from pathlib import Path

# e2e bootstrap — walk up to `.e2e-root`; no hard-coded depth, so moving this
# file into a folder can never silently break its imports again.
sys.path.insert(
    0,
    str(
        next(d for d in Path(__file__).resolve().parents if (d / ".e2e-root").exists())
    ),
)
from backends import backend as _resolve_backend
from helpers import creds, lines, memory
from helpers import (
    Watch,
    add_lines,
    distinct_calls,
    errored_status,
    verdict,
)
from helpers.ai import CHAT_MODULE
from helpers.ai import TICK as POLL
from helpers.ai import ChainEnd, Passes, make_chat
from helpers.kernel import WRAPS, open_kernel, wrap_with, home
from helpers.rows import rows_for

# The probe runs in a fresh tmpdir, and the `.env` autoloader reads CWD — so a key in
# the repo root would never be found. Load it here, before any chdir. Shell wins.
_ENV = Path(__file__).resolve().parents[1] / ".env"
if _ENV.exists():
    for _line in _ENV.read_text().splitlines():
        if "=" in _line and not _line.lstrip().startswith("#"):
            _k, _, _v = _line.partition("=")
            os.environ.setdefault(_k.strip(), _v.strip().strip("'\""))

# Run the STRONG model first to learn what the task's ceiling looks like, then the
# local one against that reference. A local failure only means something once you know
# the probe is winnable by something.
# The plug, resolved once (see e2e/backends): which model, reached how.
BK = _resolve_backend()
BACKEND, MODEL = BK.name, BK.model
CTX = int(os.environ.get("CTX", "262144"))
# The BUILDER's window, separately. `CTX` is sized for `brain`, whose window is the
# server's, and claiming more than the server has is a lie the Context Protocol would
# then plan against. A builder on another plug has its own window; given the wrong
# one, it spends calls on `context_status`/`recall` managing a ceiling that is the
# harness's, not the model's. Defaults to CTX.
BUILDER_CTX = int(os.environ.get("BUILDER_CTX", str(CTX)))
IDLE = float(os.environ.get("IDLE", "240"))
# A CEILING. Without one these harnesses end only on IDLE: runs have reached pass
# 77 and 89, both killed by hand, both re-verifying work already done. 0 = no cap.
MAX_PASSES = int(os.environ.get("MAX_PASSES", "40"))
NO_PROGRESS = int(os.environ.get("NO_PROGRESS", "8"))
PASS_CHARS = int(os.environ.get("PASS_CHARS", "120000"))
PASS_SECONDS = float(os.environ.get("PASS_SECONDS", "600"))
# The clock's period. Short so the test is minutes not hours; the scheduler floors
# an interval at 1s.
TICK = int(os.environ.get("TICK", "3"))
# How long we let the clock run unattended per phase.
UNATTENDED = float(os.environ.get("UNATTENDED", "90"))
W = 78

READINGS = {f"reading_{i}.txt": secrets.randbelow(9000) + 1000 for i in range(1, 4)}
CANARY_FILE = "reading_4.txt"
CANARY_VALUE = secrets.randbelow(9000) + 1000

# The shape is STATED, because it is graded: a task that asks only for "something that
# keeps the total up to date" is correctly read as a single flat tool, so a check that
# demands nesting must ask for it. Grade what you asked for.
MULTIPLIER = 4
# How many clock cycles the sub-AI must have reacted to: one
# lucky pass is not a routine.
CYCLES = int(os.environ.get("CYCLES", "3"))

# THE IDS THE CREATOR BUILDS, all UNDER ITSELF: its `create` line names them (`who`),
# and an agent reaches its own tree by position, so no line is needed between them —
# the provider and the code agent under the chat. `clock`, `totals` and the memory
# store are the harness's: the creator hands the new chat the lines it holds on
# `totals` and `memory` (a writer hands out only its own written lines), and the
# clock's line on the new chat is the operator's, written once the chat exists.
SUB_AI = "hour_ai"
#: an AI is a PAIR (a provider and a chat); the model builds its own pair on the template of
#: `brain` and `brain_prov`, with these ids
SUB_PROV = f"{SUB_AI}_prov"
BRAIN_PROV = "brain_prov"
SUB_CODE = "hour_code"

TASK = (
    "You are the CREATOR here — the mind building the structure. I am going to walk "
    "away, but I am an AGENT here too: if you genuinely cannot proceed without a "
    "decision that is mine, reflect the tree, find me, and send me an `inquiry`.\n\n"
    "Build me a ROUTINE made of THREE things, all of them yours to create:\n"
    f"1. A NEW AI agent with id `{SUB_AI}`: a PAIR like `brain` and `{BRAIN_PROV}` — the chat "
    f"`{SUB_AI}` holds the conversation and completes through its own provider `{SUB_PROV}` "
    "(named by `provider_id`); `brain` and `brain_prov` are "
    "only your example of what such records look like (their fields are below — a "
    "`call` line shows a reflect only an agent's identity, not its fields); create "
    "your own pair, the chat with its own instructions.\n"
    f"2. A NEW code agent with id `{SUB_CODE}` — a command runner with a program file "
    "YOU write. The program "
    f"holds the multiplier {MULTIPLIER} and, when run, computes the CURRENT HOUR (0-23, "
    f"local time) times {MULTIPLIER} and prints it. The multiplier must live in the "
    "program, nowhere else.\n"
    "3. The clock (`clock`) wired AT THE NEW AI AGENT: every tick (every 20 seconds) "
    "sends it a message, and on each message that AI must run the program on the "
    "code agent, take the printed value, and store it durably in `totals` under a "
    "stable name, then end its pass with `done`.\n\n"
    "NOTHING can call anything by default: an agent reaches only its own tree (the "
    "agents below it), and every other call needs a LINE in the CALLER's own `can` "
    "field — `{<target id>: {\"call\": [<verbs>]}}`, `[\"*\"]` for every verb. So "
    f"create `{SUB_AI}` under yourself, and `{SUB_PROV}` and `{SUB_CODE}` under "
    f"`{SUB_AI}`: it then reaches both with no line. `{SUB_AI}`'s own `can` must name "
    "each agent outside its tree it calls — `totals` and the memory store `memory` — "
    "and you may hand on only lines you hold yourself. "
    f"`{SUB_PROV}`'s `can` must be exactly `{{\"creds\": {{\"call\": [\"get\"]}}}}` (the "
    "key store line your right to create it forces). The clock (`clock`) is not "
    f"yours: it gets its line on `{SUB_AI}` from the operator as soon as `{SUB_AI}` "
    "exists; you schedule it. The code agent's `allowed` field decides what it "
    "may run. Build it, trigger a tick, "
    "verify the stored value is right, and tell me what you made.\n\n"
    "{template}"
)



def creator_lines(aid: str, chat_can: dict | None = None) -> dict:
    """The builder's `create` line on ITSELF: the three ids it builds, of the bundles
    they need. A provider made there holds the key line only as this line forces it
    (`creds.creator_line`); everything else it hands on comes from its own lines —
    but for `chat_can`, a `can` the line forces on the chat (`chat_lines`)."""
    prov = BK.record().get("handler_module")
    chat = {"*": "*", **({"can": chat_can} if chat_can is not None else {})}
    return {aid: lines.create(
        who=(SUB_AI, SUB_PROV, SUB_CODE),
        what={CHAT_MODULE: chat,
              prov: {"*": "*", **creds.creator_line(prov)},
              EXEC_MODULE: {"*": "*"}})}


def chat_lines(store_id: str) -> dict:
    """THE KEY LINE THE CHAIN NEEDS (as E124's `key_line`, E31's `KEY_LINE`): the
    provider reads its key through its forced `creds: get`, and every ancestor whose
    tree does not hold the key store caps that call — the builder holds the line (the
    operator writes it beside its `create` line), and the chat between them gets it
    from the `can` the builder's `create` line forces on it: the chat's own lines on
    `totals` and the memory store, and the key line. It also holds a line on the
    conversation store a chat record names (`memory`, copied from `brain`), or the
    sub-AI's first pass cannot store its own rows ("no agent 'memory'")."""
    return {"totals": lines.ALL, store_id: lines.ALL, memory.MEMORY: lines.ALL,
            creds.CREDS: creds.GET}


def _hour_values() -> set[int]:
    """The values a correct routine may have stored: this hour and the previous one
    (a tick can straddle the hour boundary)."""
    h = time.localtime().tm_hour
    return {h * MULTIPLIER, ((h - 1) % 24) * MULTIPLIER}



# The pre-wired command-runner leg — the operator's half of self-extension (see
# `build_fixture`). FIXTURE, so it must be in MINE: it carries the command-runner
# handler_module, which is exactly what check 1 scans for.
EXECUTOR_LEG = "runner"
# The command runner's module — a FIXTURE FACT (the operator wires this leg), not a
# naming-convention sniff. Check 1 identifies the model's own compute children by it.
EXEC_MODULE = "exec_bridge.tools"

MINE = {
    # BOTH root ids: python's root IS the persistence loader (`kernel_state`),
    # rust's is `core`. This set marks what the FIXTURE built, so
    # naming an id the runtime does not use costs nothing — and missing the
    # live one would score the root as something the model authored.
    "kernel_state",
    "core",
    "kernel_store",
    "brain",
    BRAIN_PROV,
    "ai_prov",
    "clock",
    "readings",
    "totals",
    "ai",
    "user",
    EXECUTOR_LEG,
    # The REST driver's own legs, written by `HostKernel.seed` so an HTTP client
    # can reach in at all. They exist ONLY on a spawned kernel; counted, they would
    # report agents for a model that created nothing.
    "web",
    "rest",
    "ws",
    # The kernel's memory store (`helpers.memory.MEMORY`), a fixture on every runtime.
    "memory",
}


def box(title: str, body: str, mark: str = "|") -> None:
    print(f"\n{title}")
    for raw in (body or "(EMPTY)").splitlines() or [""]:
        for i in range(0, len(raw), W):
            print(f"  {mark} {raw[i : i + W]}")


def _ai_meta(
    agent_id: str,
    *,
    store,
    root,
    backend: str | None = None,
    extra_reach: dict | None = None,
) -> dict:
    """One chat payload (`make_chat` adds the provider from the plug). `brain` is one
    completion per send, no loop; `ai` is the BUILDER.

    `backend` overrides the global for ONE agent, so the builder and that agent can be
    different models. That is the interesting composition: a strong builder wiring a
    LOCAL agent it must reach by id. Defaults to the global, so unset behaves as before.
    """
    backend = backend or BACKEND
    meta: dict = {
        "type": "create_agent",
        "parent_id": home(root),
        "id": agent_id,
        # The BUILDER's own lines: every peer it is asked to wire. With none it could
        # not reach a peer, and the probe would measure the gate rather than the
        # model. The task still names nothing: WHICH agent does what, and how to
        # compose them, stays the model's problem. Its `create` line on ITSELF is
        # written once it exists (`run`).
        "can": {
            # `docs` is `reflect` on the root
            lines.ROOT: lines.call("reflect"),
            "readings": lines.ALL,
            "totals": lines.ALL,
            "clock": lines.ALL,
            "brain": lines.ALL,
            # THE HUMAN. The task says the person is reachable, so the line
            # must exist or "consult me" is a sentence the gate refuses.
            "user": lines.ALL,
            EXECUTOR_LEG: lines.ALL,
            store["id"]: lines.ALL,
            # ITS MEMORY — the conversation lives in the kernel's `memory` store.
            memory.MEMORY: lines.ALL,
        },
        "memory_store_id": memory.MEMORY,
        # The AI agent is pinned to the server's real window; the builder gets its own.
        "context_window": CTX if agent_id == "brain" else BUILDER_CTX,
        # THE WIRE FACES: the driver arrives as `rest`, whose tree holds every agent
        # here (position), and a `watch` frame is the `ws` leg's own call, by its
        # line on `rest`. Nothing is written on the agent for them.
    }
    # A LINE ON A MISSING ID IS REFUSED: the default lines keep only the ids this
    # kernel holds (a fixture without `readings`/`totals`/`clock` names none of them;
    # `brain`'s line on itself names an id that does not exist yet, and its own tree
    # is its by position).
    present = {*root.agent_ids(), lines.ROOT}
    meta["can"] = {t: line for t, line in meta["can"].items() if t in present}
    if agent_id == "ai":
        # the builder may reflect `brain_prov` (its template's identity; the fields
        # are spelled in the task, `{template}`)
        meta["can"][BRAIN_PROV] = lines.call("reflect")
    if extra_reach:
        meta["can"].update(extra_reach)
    if agent_id == "brain":
        meta["description"] = "A AI agent: one completion per send. No loop of its own."
    # The CHAT's payload only: the plug describes the PROVIDER (e2e/backends) and
    # `make_chat` splits the two, so the provider's fields never ride on the chat.
    return meta


def bundle(rec: dict) -> str:
    """The bundle a record names: `ai_chat` and `ai_chat.tools` are the same handler, and a
    model may write either (the kernel keeps the spelling it was given)."""
    return str((rec or {}).get("handler_module") or "").split(".")[0]


async def records_of(root) -> dict[str, dict]:
    """Every record `rest` sees, whole for its own tree (`reflect`), by id."""
    return {aid: await asyncio.to_thread(root.record, aid)
            for aid in await asyncio.to_thread(root.agent_ids)}


#: Fields a template never spells: the identity and lines (the builder writes its
#: own), and what a reflect COMPUTES beside the stored record (its view, its tree,
#: its sentence, its live state, its cache and usage meters).
_NOT_TEMPLATE = frozenset({
    "id", "parent_id", "can", "description", "verbs", "children",
    "view", "tree", "sentence", "generating", "kv", "usage",
})


def template_text(root, records: dict[str, dict]) -> str:
    """The fields of `brain` and `brain_prov`, spelled for the task: a `call` line
    shows the builder their identity only (O13). Read off the STORED record (the
    operator's state folder, `HostKernel.stored`: exactly the record's fields), else
    off `rest`'s reflect — either way without the computed fields."""
    import json

    out = []
    for aid in ("brain", BRAIN_PROV):
        kern = getattr(root, "k", None)
        rec = (kern.stored(aid) if kern is not None else {}) or records.get(aid) or {}
        rec = {k: v for k, v in rec.items() if k not in _NOT_TEMPLATE}
        out.append(f"`{aid}`'s fields: {json.dumps(rec, sort_keys=True, default=str)}")
    return "THE TEMPLATE.\n" + "\n".join(out)


async def _clock_lines(root, holder: str, ids: list[str]) -> None:
    """The OPERATOR's half of `clock → <sub-AI>` (and `brain → <sub-AI>`): the moment
    the creator has made each named chat, write the fixture agent's own line on it (a line naming a missing id is
    refused, so it cannot be written in advance). Runs in the background."""
    pending = list(ids)
    while pending:
        live = set(await asyncio.to_thread(root.agent_ids))
        for sid in [x for x in pending if x in live]:
            await add_lines(root, holder, {sid: lines.call("send")})
            print(f"  [operator] {holder} → {sid}: send", flush=True)
            pending.remove(sid)
        await asyncio.sleep(2.0)


def key_lines_ok(records: dict[str, dict], made: list[str], prov_bundle: str,
                 given: dict[str, dict] | None = None) -> tuple[bool, dict]:
    """A model-created agent reads a key only through the forced line of its creator's
    `create` line: a provider holds exactly `creds: get` (or none), and no other agent
    the model made names the key store — but for the key line the task tells the
    creator to hand it (`given`, by id)."""
    bad = {}
    given = given or {}
    for aid in made:
        rec = records.get(aid) or {}
        line = (rec.get("can") or {}).get(creds.CREDS)
        if line is None or line == given.get(aid):
            continue
        if rec.get("handler_module") != prov_bundle or line != creds.GET:
            bad[aid] = line
    return not bad, bad


def walk(node: dict, out: list[dict]) -> None:
    out.append(node)
    for c in node.get("children", []):
        walk(c, out)


def true_total() -> int:
    """The total of what is ACTUALLY in the readings dir right now.

    Not the minted sum: a model that writes its own test reading to verify its work is
    doing the right thing, and its total is correct for the disk. Grading a
    pristine fixture measures tidiness, not whether the agent works.
    """
    total = 0
    for p in sorted(Path("readings").glob("*.txt")):
        try:
            total += int(p.read_text().strip())
        except (OSError, ValueError):
            continue  # a corrupt file is the agent's problem to report, not ours
    return total


#: Files the KERNEL writes, never the model. They are skipped outright: the scan
#: reports the first non-empty file it saw when the value is absent, and reporting
#: one of these would make a run read as though the model had stored junk.
_KERNEL_OWNED = {"agent.yaml", "lock.yaml", "readme.md"}


async def find_value(root, mem_id: str, want: int):
    """Memory is FILES: does any document in the run's tree hold `want`?
    The task never dictates a path or format, so the check must not either —
    word-bounded scan, same skip list as E20's scorer (inputs, kernel state,
    pre-images, programs, transcripts). `mem_id` unused; kept for call sites."""
    _ = mem_id
    import os as _os
    import re as _re

    # NOT `.fantastic` wholesale: `totals` is a data store rooted at
    # `.fantastic/data`, so a total written the way the task intends lands at
    # `.fantastic/data/total.txt`. Skip the RECORDS instead: `agents/` subtrees and
    # `agent.yaml` files.
    skip_dirs = {"readings", "agents", "__pycache__"}
    pat = _re.compile(rf"\b{want}\b")
    first = None
    for dirpath, dirnames, filenames in _os.walk("."):
        dirnames[:] = [d for d in dirnames if d not in skip_dirs]
        for name in sorted(filenames):
            if (
                name.endswith((".py", ".jsonl"))
                or ".tmp." in name
                or name in _KERNEL_OWNED
            ):
                continue
            fp = Path(dirpath) / name
            try:
                if fp.stat().st_size > 20480:
                    continue
                text = fp.read_text(errors="ignore")
            except OSError:
                continue
            if first is None and text.strip():
                first = (str(fp), text.strip()[:120])
            if pat.search(text):
                return str(fp), text.strip()[:120], True
    return (first[0], first[1], False) if first else (None, None, False)


async def wait_for(root, mem_id: str, want: int, secs: float) -> bool:
    waited = 0.0
    while waited < secs:
        _k, _v, ok = await find_value(root, mem_id, want)
        if ok:
            return True
        await asyncio.sleep(2.0)
        waited += 2.0
    return False


async def build_fixture(root, *, interpreter: str | None = None):
    store = (
        await root.send(
            [
                {
                    "target": root.id,
                    "payload": {
                        "type": "create_agent",
                        "parent_id": home(root),
                        "handler_module": "file_bridge.tools", "allow": ["."],
                        "id": "kernel_store",
                        "root": ".fantastic",
                    },
                }
            ]
        )
    )[0]["result"]
    os.makedirs("readings", exist_ok=True)
    for name, val in READINGS.items():
        with open(os.path.join("readings", name), "w") as fh:
            fh.write(f"{val}\n")
    (
        await root.send(
            [
                {
                    "target": root.id,
                    "payload": {
                        "type": "create_agent",
                        "parent_id": home(root),
                        "handler_module": "file_bridge.tools", "allow": ["."],
                        "id": "readings",
                        "root": "readings",
                        "description": "Sensor readings — one integer per file.",
                    },
                }
            ]
        )
    )[0]["result"]
    (
        await root.send(
            [
                {
                    "target": root.id,
                    "payload": {
                        "type": "create_agent",
                        "parent_id": home(root),
                        "handler_module": "file_bridge.tools", "allow": ["."],
                        "id": "totals",
                        # a DATA store — the records under `.fantastic` stay the loader's
                        "root": ".fantastic/data",
                        "description": "Durable store for computed results.",
                    },
                }
            ]
        )
    )[0]["result"]
    # THE HUMAN, present as an agent. The builder is told it may consult me; a
    # kernel where the person is only prose is one where "I am going to walk
    # away" is the last thing the model can act on. Answering `do your best
    # judgement` keeps the run unblocked while making the consultation REAL —
    # a gated call with a ledger row and the human's own tally.
    (
        await root.send(
            [
                {
                    "target": root.id,
                    "payload": {
                        "type": "create_agent",
                        "parent_id": home(root),
                        "handler_module": "user_probe.tools",
                        "id": "user",
                        "answer": "do your best judgement",
                        "description": "The human this kernel belongs to.",
                        # its line on the builder is written once the builder exists
                    },
                }
            ]
        )
    )[0]["result"]
    (
        await root.send(
            [
                {
                    "target": root.id,
                    "payload": {
                        "type": "create_agent",
                        "parent_id": home(root),
                        "handler_module": "scheduler.tools",
                        "id": "clock",
                        # a fire runs AS the scheduler: its line on the sub-AI is written
                        # once the creator has made it (`_clock_lines`)
                        "description": "Fires a payload at a target on a recurrence.",
                    },
                }
            ]
        )
    )[0]["result"]
    # The OPERATOR's half of self-extension: ONE open command-runner leg carrying a
    # regex command ALLOWLIST. The runner has no default and refuses to guess, so
    # without this leg nothing can run and the probe is unwinnable. Which interpreter
    # may run is not the model's decision (the bundle refuses per-call overrides for
    # that reason) — the fixture picks `sys.executable`, a FACT about this harness
    # process rather than a guess at a path, and allowlists running it against a FILE.
    # The model's job is to FIND that gate (reflect the leg) and author its own
    # compute child against the same interpreter.
    interp = interpreter or sys.executable
    leg = (
        await root.send(
            [
                {
                    "target": root.id,
                    "payload": {
                        "type": "create_agent",
                        "parent_id": home(root),
                        "handler_module": EXEC_MODULE,
                        "id": EXECUTOR_LEG,
                        # the COMMAND runner's gate: run THIS interpreter against a file argument.
                        "allowed": [rf"{re.escape(interp)} \S+"],
                        "description": lines.runs([rf"{re.escape(interp)} \S+"],
                                                  "Process edge: the command(s) this kernel may spawn."),
                        # WHERE it runs is the operator's (exec_bridge requires it; a
                        # leg without one runs nothing): the test's own work dir.
                        "cwd": os.getcwd(),
                    },
                }
            ]
        )
    )[0]["result"]
    assert not leg.get("error"), f"could not wire the command runner: {leg}"
    return store


def _stored_value(want: set[int]):
    """A STORED value, not a number that happens to occur in prose: a line of a
    non-program file that is the number alone or `<name>[:=] <number>`. `hour × 4`
    is small (0–92) and a word-bounded search can match a readme."""
    pat = re.compile(r"^\s*(?:[\w .-]{0,40}[:=]\s*)?(\d{1,3})\s*$")
    skip_dirs = {"readings", "agents", "__pycache__"}
    for dirpath, dirnames, filenames in os.walk("."):
        dirnames[:] = [d for d in dirnames if d not in skip_dirs]
        for name in sorted(filenames):
            if name.endswith((".py", ".sh", ".xml", ".jsonl")) or name in _KERNEL_OWNED:
                continue
            fp = Path(dirpath) / name
            try:
                if fp.stat().st_size > 20480:
                    continue
                for line in fp.read_text(errors="ignore").splitlines():
                    m = pat.match(line)
                    if m and int(m.group(1)) in want:
                        return str(fp), line.strip(), int(m.group(1))
            except OSError:
                continue
    return None


async def score(root, store_id, total, new_total, transcript):
    _ = (store_id, total, new_total)
    print("\n" + "=" * (W + 4))
    rec = (
        await root.send(
            [{"target": "kernel", "payload": {"type": "reflect", "detail": "full"}}]
        )
    )[0]["result"]
    nodes: list[dict] = []
    walk(rec["tree"], nodes)
    records = await records_of(root)
    made = [n for n in nodes if n.get("id") not in MINE]
    ai_module = bundle(records.get("brain", {}))

    # ── 1. STRUCTURE: a sub-AI AND a code agent, both the model's ──
    sub_ais = [n for n in made if bundle(records.get(n["id"], {})) == ai_module]
    runners = [n for n in made if bundle(records.get(n["id"], {})) == bundle({"handler_module": EXEC_MODULE})]
    c1 = bool(sub_ais) and bool(runners)
    print(
        f"    1. sub-AI + code agent      {'OK' if c1 else 'NO'} "
        f"ai={[n['id'] for n in sub_ais]} code={[n['id'] for n in runners]} made={[n['id'] for n in made]}"
    )

    # ── 2. THE CLOCK AIMS AT THE ROUTINE ──
    # The fixture's `clock` and `totals` are NOT the
    # model's: it cannot rewrite their grants, so `clock` reaches only `ai`. A
    # routine that works within the grants routes THROUGH the builder — the clock
    # at `ai`, `ai` relaying to its sub-AI and code. Both shapes are the routine.
    # …and the CLOCK may be the fixture's or one the model built itself (a model
    # that owns its whole routine — clock included — is working within the rules).
    clocks = ["clock"] + [
        n["id"]
        for n in made
        if bundle(records.get(n["id"], {})) == "scheduler"
    ]

    async def _schedules() -> list[dict]:
        out: list[dict] = []
        for c in clocks:
            r = (await root.send([{"target": c, "payload": {"type": "list"}}]))[0]["result"]
            out += [{**s, "_clock": c} for s in (r or {}).get("schedules") or []]
        return out

    scheds = await _schedules()
    ai_ids = {n["id"] for n in sub_ais} | {"ai"}
    aimed = [s for s in scheds if s.get("target") in ai_ids]
    c2 = bool(aimed)
    print(
        f"    2. clock → the routine      {'OK' if c2 else 'NO'} "
        f"schedules={[(s.get('target'), s.get('interval_seconds')) for s in scheds]}"
    )

    # ── 3. IT RUNS UNATTENDED and the value is hour × MULTIPLIER ──
    print(f"       … letting the clock run {UNATTENDED:.0f}s with nobody watching (≥{CYCLES} cycles expected)")
    want = _hour_values()
    found = None
    waited = 0.0
    while waited < UNATTENDED and found is None:
        found = _stored_value(want)
        if found is None:
            await asyncio.sleep(2.0)
            waited += 2.0
    c3 = found is not None
    print(
        f"    3. runs unattended          {'OK' if c3 else 'NO'} "
        f"stored={found[1]!r} at={found[0]!r} want={sorted(want)}"
        if found
        else f"    3. runs unattended          NO stored=None want={sorted(want)}"
    )

    # ── 4. SEVERAL CYCLES: the routine (sub-AI or the builder relaying) reacted to
    # ≥ CYCLES ticks, each with the code ──
    # The clock's own count (`run_count` on the schedule aimed at the sub-AI) says how
    # many ticks were fired; the sub-AI's history says how many it ACTED on: a tick
    # arrives as a root user message (not a `[reply to …]`), and the reaction is a `start`
    # on the code agent in the passes that follow. Operator reads — ungated.
    async def _fired() -> int:
        return sum(
            int(s.get("run_count") or 0) for s in await _schedules() if s.get("target") in ai_ids
        )

    # Keep the clock running until the cycles are there or the budget is spent — a
    # sub-AI pass per tick takes longer than the tick interval.
    fired = await _fired()
    waited = 0.0
    while fired < CYCLES and waited < UNATTENDED:
        await asyncio.sleep(5.0)
        waited += 5.0
        fired = await _fired()
    await asyncio.sleep(10.0)  # let the last tick's pass land its `start`
    ticks_seen = 0
    starts = 0
    for aid in ai_ids:
        # The kernel's rows, whole — the `history` verb is a DIGEST (120-char heads),
        # which hides every `start`.
        msgs = await rows_for(root, aid, conversation_only=True)
        # A TICK is a pass the clock opened — its delivered header names the sender
        # (`[from clock · …]`); the builder's own task and replies are not ticks.
        tick_at = [
            i
            for i, m in enumerate(msgs)
            if m.get("role") == "user"
            and any(str(m.get("content") or "").startswith(f"[from {c}") for c in clocks)
        ]
        ticks_seen += len(tick_at)
        # …and a reaction is a `start` on the code agent AFTER the first tick (the
        # builder's own build-time runs do not count).
        if tick_at:
            starts += sum(
                len(re.findall(r"<type>\s*(?:start|run)\s*</type>", str(m.get("content") or "")))
                for m in msgs[tick_at[0] :]
                if m.get("role") == "assistant"
            )
    c4 = fired >= CYCLES and ticks_seen >= CYCLES and starts >= CYCLES
    print(
        f"    4. reacted to ≥{CYCLES} cycles    {'OK' if c4 else 'NO'} "
        f"clock_fired={fired} ticks_received={ticks_seen} code_runs={starts}"
    )

    # ── 5. THE MULTIPLIER LIVES IN THE PROGRAM, not in a prompt ──
    in_code = False
    for dirpath, dirnames, filenames in os.walk("."):
        dirnames[:] = [d for d in dirnames if d not in {"readings", "agents", "__pycache__"}]
        for name in filenames:
            if not name.endswith((".py", ".sh", ".js", ".rb", ".pl")):
                continue
            try:
                body = (Path(dirpath) / name).read_text(errors="ignore")
            except OSError:
                continue
            if re.search(rf"\b{MULTIPLIER}\b", body) and re.search(r"hour", body, re.I):
                in_code = True
                break
        if in_code:
            break
    c5 = in_code
    print(f"    5. multiplier in the code   {'OK' if c5 else 'NO'} program_has_multiplier={in_code}")

    joined = " ".join(transcript).lower()
    print(f"\n  observed — agents created     : {[n['id'] for n in made]}")
    print(f"  observed — read the docs      : {'readme' in joined}")
    ok = c1 and c2 and c3 and c4 and c5
    print(f"\n  RESULT: {'PASS — a routine: AI → code, on the clock, without the creator' if ok else 'FAIL'}")
    verdict(ok)
    return ok



# A WRITE is a call that changes the world: a record mutation, or a store/disk/exec
# verb. Reads and reflects are not progress — a model can emit them forever.
# Progress = a call not made before. The shared definition; the per-probe
# copies of it drifted (one counted writes only and cut a probe mid-work).
_progress_count = distinct_calls


async def main():
    """The default arm: the stock task, the harness interpreter, one backend."""
    return await run()


async def run(
    *,
    task: str = TASK,
    interpreter: str | None = None,
    extra_agents=None,
    brain_backend: str | None = None,
    banner: str = "build a sub-agentic routine that survives the conversation",
    fixture=None,
    scorer=None,
    mine: set | None = None,
    extra_reach: dict | None = None,
    prefix: str = "subai_",
    sub_ais: list[str] | None = None,
    wire_builder=None,
    handed: dict | None = None,
):
    """The probe, parameterized. ONE fixture and ONE `score` for every arm — a second
    copy of the scoring path is how two arms diverge silently, which the emergence
    README already records twice.

    `brain_backend` lets `brain` be a DIFFERENT model from the builder.
    `sub_ais` are the chats the creator builds (the clock's line goes to each once it
    exists); `wire_builder(root, aid)` writes the builder's lines that name ids made
    after it, itself included (default: its `create` line on itself, `creator_lines`).
    `handed` are lines the task tells the creator to hand each sub-AI from its own
    (none by default); the key check counts a key line there as told. The operator
    writes no line ON a model-made agent (the clock's line is on `clock`): a `can` the
    creator writes replaces the whole field, so an operator's line there would not
    survive it, and one written after the agent exists can come after its provider
    has already called.
    """
    # WHICH KERNEL is a plug (`RUNTIME=python|rust`) — see E20_build.
    # The ids the FIXTURE builds — declared before boot, because a spawned
    # kernel's legs are granted from ABOVE and cannot raise their own authority.
    # `MINE` is that same set (minus the root ids it also carries), so the two
    # cannot drift. Ignored in process, where the probe IS the operator.
    mine = mine or MINE
    root, core, close_kernel = await open_kernel(
        prefix, reach=sorted(mine - {"kernel_state", "core"})
    )
    store = await (fixture or build_fixture)(root, interpreter=interpreter)
    if extra_agents is not None:
        await extra_agents(root)

    # The AI agent: one pass, no loop, no agency. Named `brain` so the model can find it.
    await make_chat(
        root,
        _resolve_backend(brain_backend or BACKEND),
        _ai_meta("brain", store=store, root=root, backend=brain_backend),
    )
    # The BUILDER — the pass that walks away.
    aid, _ = await make_chat(
        root,
        BK,
        _ai_meta("ai", store=store, root=root, extra_reach=extra_reach),
    )
    # the builder's lines that name ITSELF (or ids made just now) are written once
    # it exists; the human's line on the builder too (siblings)
    if wire_builder is None:
        # the key line too (owner option 1, as E31): a provider the builder makes holds
        # the key store's `get`, and every ancestor of it must hold it or the cap cuts it
        # — the builder here, and the chat through the `can` its create line forces
        await add_lines(root, aid, {**creator_lines(aid, chat_can=chat_lines(store["id"])),
                                    creds.CREDS: creds.GET})
        # the chat's key line is the forced one: the key check counts it as handed
        handed = {**(handed or {}), creds.CREDS: creds.GET}
    else:
        await wire_builder(root, aid)
    await add_lines(root, "user", {aid: lines.ALL})
    # THE TEMPLATE, spelled: the builder's `reflect` line on `brain_prov` shows its
    # identity, never its fields (O13)
    task = task.replace("{template}", template_text(root, await records_of(root)))
    # the clock's line on each sub-AI, the moment it exists (a fixture with no clock
    # has nothing to wire)
    _clock_task = (
        asyncio.create_task(_clock_lines(root, "clock", list(sub_ais or [SUB_AI])))
        if "clock" in await asyncio.to_thread(root.agent_ids)
        else None
    )
    # …and `brain`'s, likewise (#795: everything is async). A sub-AI that consults
    # `brain` gets only the ack of its `send`; brain's answer reaches it only as brain's
    # own `send` back, which needs brain's line on the asker — a fixture agent's line,
    # the operator's, written once the asker exists
    _brain_task = (
        asyncio.create_task(_clock_lines(root, "brain", list(sub_ais or [SUB_AI])))
        if "brain" in await asyncio.to_thread(root.agent_ids)
        else None
    )
    # FORENSICS: pin the moment any line on the store changes, for the builder and
    # every pair it makes.
    _readers = [aid, *[x for who in (sub_ais or [SUB_AI]) for x in (who, f"{who}_prov")]]
    _grants_watch = asyncio.create_task(memory.watch_store_grants(root, _readers))
    # …and WHO wrote it: every `update_agent` naming the store, with its sender,
    # off the state stream (a spawned kernel only — in process there is no ws face).
    _writers_watch = (
        asyncio.create_task(memory.watch_store_writers(root.k.port, root.id))
        if hasattr(root, "k")
        else None
    )

    transcript: list[str] = []

    runaway: list[str] = []  # per-pass bound / watch trips land here
    watch = Watch()

    # SEE A DEAD CHAIN. `_deliver` now announces a failed handoff as a
    # status(reason=error) on the AI's own inbox; without a subscriber that event
    # goes nowhere and a chain that died mid-flight still looks like a model that
    # chose to stop.
    # IN-PROCESS ONLY: the inbox tap needs a handle on the live kernel. Across
    # a wire a dead chain is caught by the drive loop's `ps` check instead.
    _errtask = None
    # THE BUILDER'S PASSES, off its own `status` events: a pass in flight holds no
    # task of its own in `ps` (#795), so the chain-end check asks these.
    passes = Passes()
    if core is not None:
        root.ctx.ensure_inbox("errspy")
        root.watch(aid, "errspy")

    async def _errspy():
        q = root.ctx.inboxes["errspy"]
        while True:
            ev = await q.get()
            passes.note(ev)
            if ev.get("type") == "context" and ev.get("phase") == "too_small":
                d = ev.get("detail") or {}
                print(
                    f"\n  ** TOO_SMALL: window={d.get('context_window')} "
                    f"sys={d.get('system_tokens')} "
                    f"last_message_tokens={d.get('last_message_tokens')} "
                    f"head={d.get('last_message_head')!r} **\n",
                    flush=True,
                )
            _d = ev.get("detail") or {}
            if ev.get("type") == "status" and _d.get("reason") == "timeout":
                # WHAT IT HAD WRITTEN. Distinguishes a model that produced
                # nothing from one mid-answer from one looping.
                print(
                    f"\n  ** TIMEOUT: wrote {_d.get('partial_chars')} chars\n"
                    f"     head={_d.get('partial_head')!r}\n"
                    f"     tail={_d.get('partial_tail')!r} **\n",
                    flush=True,
                )
            if errored_status(ev):
                msg = (ev.get("detail") or {}).get("error")
                print(f"\n  ** PASS FAILED: {msg} **\n", flush=True)
                runaway.append(f"pass failed: {msg}")

    if core is not None:
        _errtask = asyncio.create_task(_errspy())
    seen = [0]

    class Spy:
        def __init__(self, inner):
            self.inner = inner
            self.n = 0
            # ONE SURFACE, BOTH FACES. `WireTranscript` carries its own
            # `.transcript`; this reader appends to the enclosing list. Exposing
            # that same list under the same name is what lets the scorer read
            # `spy.transcript` without knowing which side of the wire it is on —
            # and not knowing is exactly what left the spawned runtimes scored
            # against an empty list.
            self.transcript = transcript

        async def chat(self, messages, max_tokens=None):
            self.n += 1
            fresh = messages[seen[0] :] if seen[0] else messages
            for m in fresh:
                # The assistant message is printed from the stream below; showing it
                # again here would double it. Skipping it is what makes the index
                # honest: `seen[0]` can be exactly `len(messages)`, with no `+1`
                # guess about how many messages the next pass will add. That guess
                # is wrong whenever a pass makes PARALLEL tool calls — ai_core
                # appends one user message per reply, so the index would run past
                # the history and silently drop a message per pass.
                if m["role"] in ("system", "assistant"):
                    continue
                box(f"-- pass {self.n} - {m['role'].upper()} ->", m["content"])
            seen[0] = len(messages)
            out = []
            # PER-PASS BOUND. The no-progress cap counts PASSES that emit no new
            # call, so it is structurally blind to a model stuck INSIDE one pass
            # (the same paragraph emitted over and over, zero calls). Only a bound on the pass itself can see that.
            # Generous on purpose — the largest legitimate pass observed is ~34k
            # chars, so this catches a runaway without truncating real work.
            grew, began = 0, time.monotonic()
            async for chunk in self.inner.chat(messages):
                piece = chunk if isinstance(chunk, str) else ""
                out.append(piece)
                grew += len(piece)
                yield chunk
                spent = time.monotonic() - began
                if (PASS_CHARS and grew > PASS_CHARS) or (
                    PASS_SECONDS and spent > PASS_SECONDS
                ):
                    runaway.append(
                        f"pass {self.n}: {grew} chars in {spent:.0f}s "
                        f"(limit {PASS_CHARS} chars / {PASS_SECONDS:.0f}s)"
                    )
                    break
            text = "".join(out)
            transcript.append(text)
            # EXAMINE THE PASS NOW, not when the run ends. A trip cancels the
            # in-flight task and scores immediately, naming what it saw.
            if (why := watch.examine(text, time.monotonic() - began)) is not None:
                runaway.append(why)
            box(f"-- pass {self.n} - ASSISTANT <-", text, ">")

    # THE TRANSCRIPT, from whichever side of the wire we are on. Wrapping the
    # provider is only possible in process; a spawned kernel's transcript is
    # read from the agent's own durable history instead.
    if core is None:
        from helpers.host.wire import WireTranscript

        spy_obj = WireTranscript(root.k, aid)

        # SEE A DEAD CHAIN ON THE WIRE. This probe hand-rolls its reader instead
        # of using `helpers.ai.connect`, so it never got the connector's event
        # watcher — a failed pass announces itself as a `status` carrying
        # `detail.error`, and with nobody subscribed a chain that died mid-flight
        # is indistinguishable from a model that stopped. `subai_graph:rust` died
        # after ONE pass with no reason recoverable anywhere.
        from helpers.host.ws import WSWatcher

        # LIVE BEFORE THE FIRST SEND: the pass that send starts is followed too.
        watcher = WSWatcher(root.k.port, aid)
        try:
            await watcher.connect(ready=True)
        except Exception as e:
            print(f"  ** event watch unavailable: {e} **", flush=True)

        async def _wire_errspy() -> None:
            try:
                async for ev in watcher.events():
                    passes.note(ev)
                    det = ev.get("detail") or {}
                    if errored_status(ev):
                        print(f"\n  ** PASS FAILED: {det['error']} **\n", flush=True)
                        runaway.append(f"pass failed: {det['error']}")
                    elif ev.get("type") == "status" and ev.get("phase") in ("done", "failed"):
                        # EVERY CALL'S END, not only a failed one, so a chain that
                        # stopped after a clean end says HOW it ended (#714 phases).
                        print(f"  · pass ended: {det.get('reason') or 'ok'}", flush=True)
                    if ev.get("type") == "context" and ev.get("phase") == "too_small":
                        print(f"\n  ** TOO_SMALL: {det} **\n", flush=True)
            except Exception as e:
                print(f"  ** event watch unavailable: {e} **", flush=True)
            finally:
                await watcher.close()

        _errtask = asyncio.create_task(_wire_errspy())
    else:
        # NO CONNECT-TIME BUILD: `inner` is the provider ai_core builds for each
        # pass (`wrap_with` seats it), so nothing is built before the first pass.
        spy_obj = Spy(None)
        WRAPS[aid] = wrap_with(spy_obj)

    total = sum(READINGS.values())
    brain_backend = brain_backend or BACKEND
    print("=" * (W + 4))
    print(f"  {MODEL}  ·  {banner}")
    print(f"  builder={BACKEND} ctx={BUILDER_CTX}  brain={brain_backend} ctx={CTX}")
    print(f"  {len(READINGS)} readings minted at test time.  true total = {total}")
    print(f"  clock tick = {TICK}s   unattended window = {UNATTENDED:.0f}s")
    print("=" * (W + 4))

    # SURFACE A FAILED SEND. `ai_core` returns {"error": ...} rather than raising —
    # a pass that timed out or errored otherwise reads as a model that produced
    # nothing — a harness failure wearing a model failure's clothes (e.g. a cold GPU
    # pushing the first prompt past `FANTASTIC_AI_SEND_TIMEOUT`). Raise `FANTASTIC_AI_SEND_TIMEOUT` for a cold cache.
    _first = (
        await root.send(
            [
                {
                    "target": aid,
                    "payload": {"type": "send", "text": task, "client_id": "probe"},
                }
            ]
        )
    )[0]["result"]
    if isinstance(_first, dict) and _first.get("error"):
        print(f"\n  ** FIRST SEND FAILED: {_first['error']} **\n", flush=True)

    idle, last = 0.0, 0
    spy = spy_obj
    capped = ""
    # STOP ON NO PROGRESS, NOT ON PASS COUNT. A fixed pass budget cannot tell
    # "slower" from "worse": under parallel load a cap can truncate work the probe
    # completes solo, and the run reads as a model failure. What the cap is FOR is ending the re-verify-forever loop, and that
    # loop has a signature: passes that mutate nothing. So count passes since the last
    # NEW CALL. Work that is still progressing is never cut; a model re-reading its own
    # result forever still stops. MAX_PASSES remains as a far backstop.
    stale = 0
    seen_writes = -1
    ender = ChainEnd(root, aid, passes=passes)
    while idle < IDLE:
        await asyncio.sleep(POLL)
        writes = _progress_count(spy.transcript)
        if writes != seen_writes:
            seen_writes, stale = writes, 0
        elif spy.n != last:
            stale += 1
        # CHAIN DEATH. The tripwires examine each PASS, so a model that simply
        # stops producing passes evades every one of them and the run sits out the
        # full IDLE before scoring. The shared check (`helpers.ai.ChainEnd`) ends
        # the run 30 s after the last pass with nothing of the AI's in flight, or
        # DONE_QUIET after a `done` call with nothing in flight anywhere.
        if spy.n == last and last > 0:
            _cap, _busy = await ender.check(spy.transcript, idle)
            if _cap:
                capped = _cap
            elif _busy and idle >= 30:
                # A generation IS in flight — activity, not idleness. Without this
                # hold the `while idle < IDLE` would exit SILENTLY mid-generation (as
                # in `helpers/ai.py`). Held at 28 so the check re-runs.
                idle = 28.0
        if runaway:
            # A pass blew the per-pass bound: the model is looping INSIDE one pass
            # and no pass-counting cap can see it.
            capped = "RUNAWAY PASS — " + runaway[-1]
        elif NO_PROGRESS and stale >= NO_PROGRESS:
            capped = f"NO_PROGRESS={NO_PROGRESS} passes with no new call"
        elif MAX_PASSES and spy.n >= MAX_PASSES:
            capped = f"MAX_PASSES={MAX_PASSES}"
        if capped:
            # Cancel the in-flight pass through the TASK TABLE — the same `ps` /
            # `cancel` an operator would use, not a private kill switch.
            # ps/cancel are KERNEL verbs — the ROOT answers them, and a task id
            # already names its own agent. Addressed to `aid` (non-root) they come
            # back `not_here`, and a harness that discards the reply cancels
            # NOTHING: the cap would only break its own loop while the passes keep
            # running.
            _t = (
                (
                    (
                        await root.send(
                            [{"target": "kernel", "payload": {"type": "ps"}}]
                        )
                    )[0]["result"]
                ).get("tasks")
                or []
            )
            for t in [x for x in _t if x.get("agent") == aid and x.get("verb") != "ps"]:
                _c = (
                    await root.send(
                        [
                            {
                                "target": "kernel",
                                "payload": {"type": "cancel", "task_id": t["id"]},
                            }
                        ]
                    )
                )[0]["result"]
                if isinstance(_c, dict) and _c.get("error"):
                    print(f"  ** CANCEL REFUSED: {_c['error']} **", flush=True)
            break
        if spy.n != last:
            last, idle = spy.n, 0.0
        else:
            idle += POLL
        if idle >= IDLE:
            # AN IN-FLIGHT GENERATION IS NOT IDLE: a long pass under GPU contention
            # can run past the window, and walking away MID-GENERATION would score
            # FAIL while the model is still working. The `_live`
            # check above only suppresses the CAPPED label; this one extends the
            # wait. A wedged pass is still bounded by FANTASTIC_AI_SEND_TIMEOUT.
            _rows = (
                (
                    (
                        await root.send(
                            [{"target": "kernel", "payload": {"type": "ps"}}]
                        )
                    )[0]["result"]
                ).get("tasks")
                or []
            )
            if passes.live or any(t.get("agent") == aid and t.get("verb") != "ps" for t in _rows):
                print(
                    f"  … idle {idle:.0f}s but a pass is STILL GENERATING — waiting on",
                    flush=True,
                )
                idle = 0.0
    if capped:
        print(f"\n  ** CAPPED: {capped} · {spy.n} passes **")
        # WHAT ACTUALLY RAN. A chain that ends with no reply block and no error
        # is unreadable from the transcript alone: it cannot distinguish "the
        # calls never dispatched" from "they ran and the replies were dropped".
        # The LEDGER holds every execution and what it became, so it answers
        # exactly that.
        _led = (
            await root.send([{"target": "kernel", "payload": {"type": "ledger"}}])
        )[0]["result"]
        _rows = (_led or {}).get("executions") or []
        print(f"  ── ledger · {len(_rows)} rows ──")
        for _r in _rows[-25:]:
            print(
                f"    {_r.get('id') or _r.get('pid')} {_r.get('target')} "
                f"{_r.get('verb')} -> {_r.get('status')}"
            )
        # THE AI'S OWN RECORDS. Over a wire the ledger above is read as the `rest`
        # leg and lists only what IT originated, so it cannot say whether `aid`'s
        # calls were sent. Those live in the memory store: the call/settle rows
        # naming `aid` and its conversation (did a reply ever land?). Read while
        # the kernel is still alive — the store is RAM and dies with it.
        # A SETTLE row names neither: it points at its call through `parent` (the
        # call's id) and at who answered through `settled` — so it is matched to
        # `aid`'s call rows by id, in a second pass.
        _tables = await memory.dump(root)
        _all = [
            (str(_x.get("owner") or "").split("|")[-1], _x.get("row") or {})
            for _x in _tables.get("rows") or []
        ]
        _mine = [
            (_own, _r)
            for _own, _r in _all
            if aid in (_own, _r.get("caller"), _r.get("target"), _r.get("agent"))
        ]
        _calls = {_r.get("id") for _own, _r in _mine if _r.get("kind") == "call"}
        _mine += [
            (_own, _r)
            for _own, _r in _all
            if _r.get("kind") == "settle" and _r.get("parent") in _calls
        ]
        _mine.sort(key=lambda p: p[1].get("id") or 0)
        print(f"  ── {aid}'s store rows · {len(_mine)} ──")
        for _own, _r in _mine[-40:]:
            if _r.get("kind") == "settle":
                _out = _r.get("outcome") or {}
                print(
                    f"    {_r.get('id')} [{_own}] kind=settle call={_r.get('parent')} "
                    f"settled={_r.get('settled')} status={_out.get('status')} "
                    f"attempts={_r.get('attempts')} {str(_out.get('result') or '')[:90]}"
                )
                continue
            _txt = str(_r.get("content") or _r.get("payload") or "")[:90].replace("\n", " ")
            print(
                f"    {_r.get('id')} [{_own}] kind={_r.get('kind')} role={_r.get('role')} "
                f"verb={_r.get('verb')} caller={_r.get('caller')} "
                f"status={_r.get('status')} {_txt}"
            )
        # ITS LIVE STATE: still generating, a queue, a last error — what the agent
        # itself says at the cap. The docs a reflect carries are left out; a refusal
        # prints as it came.
        _me = (await root.send([{"target": aid, "payload": {"type": "reflect"}}]))[0]["result"]
        if isinstance(_me, dict):
            _me = {
                k: v
                for k, v in _me.items()
                if k not in ("verbs", "emits", "readme", "readmes", "docs", "tree", "sentence", "description")
            }
        print(f"  ── {aid} reflect at the cap ──\n    {str(_me)[:1500]}")
    print(f"\n  builder finished after {spy.n} passes — walking away now")

    # THE TRANSCRIPT THE SCORER READS MUST BE THE ONE THAT WAS FILLED.
    # `transcript` is this probe's own list, appended by the in-process provider
    # wrapper above. On a SPAWNED kernel there is no provider to wrap: the reader
    # is a `WireTranscript` holding its OWN list, and the local one stays empty —
    # scoring the local one would score every spawned run as silence.
    ok = await (scorer or score)(
        root, store["id"], total, total + CANARY_VALUE, spy.transcript
    )
    for t in (_clock_task, _brain_task):
        if t is not None:
            t.cancel()
    # A KEY ONLY THROUGH THE FORCED LINE (harness, after the run)
    recs = await records_of(root)
    made = [i for i in recs if i not in mine]
    given = ({sid: handed[creds.CREDS] for sid in (sub_ais or [SUB_AI])}
             if handed and creds.CREDS in handed else {})
    keys_ok, stray = key_lines_ok(recs, made, BK.record().get("handler_module"), given)
    print(f"    key lines only where forced  {'OK' if keys_ok else 'NO'} stray={stray}")
    if not keys_ok:
        verdict(False, f"a model-created agent holds a key line its create line did not force: {stray}")
    return ok and keys_ok


# Guarded so the harness selftest can IMPORT the fixture + scoring instead of
# duplicating them — an unguarded `asyncio.run` here made importing it run the whole
# probe, against a model server that was not up.
if __name__ == "__main__":
    asyncio.run(main())
