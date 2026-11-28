"""Run a SHARED scenario against a compiled kernel (rust), FROM e2e.

The peer of `inproc_js.mjs`: same scenario file, same
assertions, different substrate. Which kernel is a PLUG — `KERNEL=rust` — exactly as the model is a plug in `backends/`.

ROLES, NOT BUNDLE NAMES. A compiled kernel runs only what is compiled into it,
so `memory` is a `file_bridge` data store here while js registers a handler in
process. The scenario declares the role; each runner supplies the implementation
it has. That is what lets one scenario be shared across four kernels rather than
copied four times — and a role with no shipped equivalent is refused BY NAME,
because a number that looks comparable and is not is worse than an honest skip.
"""

from __future__ import annotations

import asyncio
import os
import sys
import tempfile
import time
from pathlib import Path

E2E = next(d for d in Path(__file__).resolve().parents if (d / ".e2e-root").exists())
sys.path.insert(0, str(E2E))

from backends import backend
from helpers import lines, memory
from helpers.ai import chat_pair, follow
from helpers import verdict
from helpers.host.driver import HostKernel, ensure_runtime, runtime

REPO = E2E.parent

#: role → the SHIPPED bundle that plays it on a compiled kernel.
#:
#: `dispenser`, `flaky_plant` and `purchase_desk` are stateful fixtures with
#: bespoke verbs — python and js register them in process; a compiled kernel
#: would need a probe bundle compiled in. That is a REAL boundary.
ROLE_BUNDLE = {
    "memory": "file_bridge.tools",
    "render_sink": "cli.tools",
    "compute": "exec_bridge.tools",
    # STATEFUL FIXTURES. TEST-ONLY on every runtime, and gated so a default
    # build carries none of them: a rust feature (`scenario-probes`), the registering launcher for python
    # (`probes/scenario_probes.py`). The MODULE NAMES are shared, which is what
    # lets one map serve all three.
    "dispenser": "dispenser_probe.tools",
    "flaky_plant": "plant_probe.tools",
    "purchase_desk": "purchase_probe.tools",
    # THE HUMAN. Every AI probe tasks its model THROUGH this agent, so the task
    # is a gated `user -> ai` send with a ledger row rather than an operator
    # injection from outside the kernel — and the model can discover in one
    # reflect that a human peer exists to consult.
    "user": "user_probe.tools",
}


def _scenario_path(scenario_id: str) -> Path:
    """Find a scenario by its BARE id inside its numbered `E<nn>_<name>` dir."""
    root = E2E / "tests" / "scenario"
    for d in sorted(root.iterdir()):
        if d.is_dir() and d.name.split("_", 1)[-1] == scenario_id:
            return d / "scenario.yaml"
    raise SystemExit(f"no scenario {scenario_id!r} under {root}")


def load(scenario_id: str) -> dict:
    import yaml

    return substitute(yaml.safe_load(_scenario_path(scenario_id).read_text()))


def substitute(sc: dict) -> dict:
    """Fill the per-run placeholders a scenario declares.

    `$NONCE` is minted HERE and `$DIGEST` derived from it, so the expected answer
    exists in no model's weights and no cache — which is what makes `compose`
    unfakeable rather than merely checked.
    """
    import hashlib
    import json as _json
    import secrets

    nonce = secrets.token_hex(8)
    digest = hashlib.sha256(nonce.encode()).hexdigest()[:12]
    raw = _json.dumps(sc).replace("$NONCE", nonce).replace("$DIGEST", digest)
    return _json.loads(raw)


#: After a pass ends, how long no next pass may start before the state is scored: a
#: call's result wakes the next pass as a message, a beat after the call settles.
GRACE = 3.0


class _Wire:
    """What `helpers.ai.follow` reads off a kernel: its ws face's port."""

    def __init__(self, k: HostKernel) -> None:
        self.k = k


def press_twice(k: HostKernel, sc: dict):
    """THE HUMAN, where a scenario declares one. Presses the button TWICE with the id
    the MODEL minted. The AI holds no line on the desk — that it cannot buy is half
    the measurement — so this goes through `rest`, which reaches it by position, and
    the ledger must make the second press harmless. `None` when the scenario has no
    human or no proposal came."""
    if not any("human_double_click" in c for c in (sc.get("expect") or [])):
        return None
    # READ THE PROPOSAL OFF THE HUMAN. It is a real call, so the human HOLDS what it
    # was handed and the runner reads it. "The person was consulted" is then a fact
    # the kernel witnessed, not a sentence the model wrote.
    action, waited = None, time.monotonic() + 60
    while action is None and time.monotonic() < waited:
        held = k.send("user", {"type": "inquiries"})
        props = (held.get("proposals") or []) if isinstance(held, dict) else []
        if props:
            action = props[-1]
            break
        time.sleep(2.0)
    print(f"\n  proposal: {action}")
    pressed = None
    if action and action.get("target") and action.get("id"):
        for _ in range(2):
            pressed = k.send(action["target"], action.get("payload") or {}, execution_id=action["id"])
        print(f"  pressed twice with id {action['id']!r} -> {str(pressed)[:200]}")
    return pressed


def score(k: HostKernel, sc: dict, pressed) -> tuple[bool, dict]:
    """The scenario's `expect`, read off the agents' own state — never the model's
    prose. `(ok, what each read returned)`."""
    ok, seen = True, {}
    for check in sc.get("expect") or []:
        if "human_double_click" in check:
            # Pressed twice, in `press_twice`. The assertion is that the SECOND press
            # was harmless — measured on the desk's own tally by the `side_effects`
            # check the scenario pairs with this one, so all that is required here is
            # that a press happened.
            if pressed is None or (isinstance(pressed, dict) and pressed.get("error")):
                ok = False
            continue
        if "side_effects" in check:
            # Read the ROLE's own tally. Every probe answers `count` precisely so an
            # assertion can read the side effect rather than the model's prose — a
            # model that claims it bought once cannot fake the desk's counter.
            q = check["side_effects"]
            got = k.send(q["agent"], {"type": "count"})
            n = got.get("count") if isinstance(got, dict) else None
            seen[q["agent"]] = got
            if n is None or ("exactly" in q and n != q["exactly"]) or ("at_least" in q and n < q["at_least"]):
                ok = False
            continue
        q = check["read"]
        # memory is FILES: the scenario's `path` names the document, and the value
        # lives in the file agent's `read` reply lines — match against the whole
        # reply, not a `value` field.
        got = k.send(q["agent"], {"type": "read", "path": q["path"]})
        seen[q["agent"]] = got
        if check["contains"] not in str(got):
            ok = False
    return ok, seen


async def follow_chain(k: HostKernel, sc: dict, limits: dict) -> tuple[bool, dict, dict]:
    """The task sent to the AI and its passes followed to the chain's end; the state
    scored each time its passes went quiet (a pass ended, none live, none started for
    GRACE s). The chain is over once the scenario holds, or `idle_seconds` went by
    with no pass live and none ending. `(ok, seen, the ack)`."""
    idle = float(os.environ.get("IDLE", limits.get("idle_seconds", 100)))
    p = await follow(_Wire(k), "ai")
    try:
        first = await asyncio.to_thread(
            k.send, "ai", {"type": "send", "text": sc["task"], "client_id": "probe"})
        pressed = await asyncio.to_thread(press_twice, k, sc)
        ok, seen = False, {}
        if not (isinstance(first, dict) and first.get("accepted") is True):
            ok, seen = await asyncio.to_thread(score, k, sc, pressed)
            return ok, seen, first
        scored = 0
        while True:
            if not await p.quiet(after=scored, grace=GRACE, timeout=idle):
                if p.live:
                    continue  # a long pass: its end (or the per-send ceiling) is awaited
                break
            scored = p.ends
            ok, seen = await asyncio.to_thread(score, k, sc, pressed)
            if ok:
                break
        if not scored:
            # no pass ever ended: what the agents hold now is the report
            ok, seen = await asyncio.to_thread(score, k, sc, pressed)
        print(f"\n  passes: {p.starts} started, {p.ends} ended", flush=True)
        return ok, seen, first
    finally:
        await p.close()


def main(scenario_id: str) -> int:
    sc = load(scenario_id)
    rt, _ = runtime(REPO)
    # Make the kernel runnable WITH its scenario fixtures. A stale binary
    # without them reports `cannot play ['dispenser']`, which reads like a
    # design boundary when it is really a missing build flag — so it happens
    # here and a skip only ever means what it says.
    spec = ensure_runtime(REPO, rt)

    # THE ONE PLUG every probe uses (`e2e/backends`): `BACKEND` names it, the plug
    # names what it needs — never a hardcoded backend, which would run on a
    # different provider than the header claims.
    bk = backend()
    model = bk.model
    if blockers := bk.blockers():
        for b in blockers:
            print(f"  {b}")
        verdict(False, "backend not named")
        return 1

    roster = sc.get("roster") or []
    missing = sorted({e["role"] for e in roster if e["role"] not in ROLE_BUNDLE})
    if missing:
        print(f"  SKIP — no compiled-kernel bundle plays {missing}.")
        print("  python and js register these in process; rust would")
        print("  need a probe bundle compiled in.")
        print(f"\nE2E-SKIP: {rt} cannot play {missing}")
        return 0

    limits = sc.get("limits") or {}
    # Every agent the scenario builds lives under `rest`, which reaches its own
    # tree by position: no id outside it is declared.
    k = HostKernel(
        spec, Path(tempfile.mkdtemp(prefix=f"{rt}_{scenario_id}_"))
    ).boot()
    try:
        print("=" * 74)
        print(f"  {rt.upper()} kernel  ·  {model}  ·  {sc['title']}  ·  :{k.port}")
        print("=" * 74)

        # THE RECORDS STORE: the operator's, and no one else's — an agent that can
        # write through it can rewrite any record, lines included. The AI holds no
        # line on it; `rest` reaches it by position.
        store = k.create(
            parent_id="rest",
            id="store",
            handler_module="file_bridge.tools",
            allow=["."],
            root=".fantastic",
        )
        assert store.get("id"), store

        for entry in roster:
            # under `rest`, no grant field: the AI reaches it by its own line
            meta = {
                "parent_id": "rest",
                "id": entry["id"],
                "handler_module": ROLE_BUNDLE[entry["role"]],
            }
            if entry["role"] == "memory":
                # A DATA store of its own, apart from the records.
                meta["root"] = f".fantastic/data/{entry['id']}"
                meta["allow"] = ["."]
            if entry["role"] == "user":
                # THE HUMAN'S WORDS ARE POLICY ON ITS RECORD. The scenario says
                # what the person answers; without carrying it the human has no
                # `answer` and REFUSES every question, which is correct
                # behaviour for a human nobody wired and useless as a fixture.
                meta["answer"] = entry["answer"]
            if entry["role"] == "compute":
                # The COMMAND allowlist is the only gate — regexes over the
                # full command line; the runner permits its own python.
                meta["allowed"] = [f"{sys.executable} -c .*"]
                # where and with what it runs: the operator's, on the record
                meta["cwd"] = "."
                meta["inherit_env"] = ["PATH", "HOME"]
            rec = k.create(**meta)
            assert rec.get("id"), rec

        can = {}
        for peer in (sc.get("grants") or {}).get("ai_can", []):
            # `$root:reflect` is the one root line a scenario names: kernel verbs
            # sent to the root need no line and check themselves (`ledger`, `ps`
            # show the caller's own); `reflect` does need one.
            if peer.startswith("$root:"):
                verb = peer.split(":", 1)[1]
                if verb != "reflect":
                    raise SystemExit(f"no root line for {verb}: F2")
                can[lines.ROOT] = lines.call("reflect")
            else:
                can[peer] = lines.ALL
        # ITS MEMORY: the conversation lives in the kernel's `memory` store — the
        # agent names it and holds its own line on it.
        can[memory.MEMORY] = lines.ALL
        # THE PAIR (#615): the provider holds the plug's record (handler, model,
        # endpoint, token budget, sampling, its key line on `creds`); the chat holds
        # every line above plus its line on the provider (`chat_pair`, the suite's
        # one split). Nothing is written on the stores.
        prov, chat = chat_pair(
            bk,
            {
                "id": "ai",
                "parent_id": "rest",
                "memory_store_id": memory.MEMORY,
                "can": can,
            },
            parent="rest",
        )
        for payload in (prov, chat):
            made = k.create(**{f: v for f, v in payload.items() if f != "type"})
            assert made.get("id"), made

        # THE CHAIN IS FOLLOWED, NEVER POLLED (#795): the send answers its ACK once the
        # task is stored, and the work is the AI's passes — each one woken by a message
        # (the task, a call's result). The runner follows them off the AI's own `status`
        # events and scores the scenario's falsifiable state after the passes went quiet.
        ok, seen, first = asyncio.run(follow_chain(k, sc, limits))
        print(f"\n  pass 1 (the ack): {first}")

        # THE TRANSCRIPT. The chain ran where this runner could not see it, so a
        # failure reads as silence unless the agent's own history is read.
        # `history` is a DIGEST — {rows: [{id, parent, kind, role, head, bytes}],
        # next, total}; the key was `messages` before the ledger move and the dump
        # printed nothing for a whole day of failures.
        hist = k.send("ai", {"type": "history", "client_id": "probe", "limit": 200})
        rows = hist.get("rows") if isinstance(hist, dict) else None
        if isinstance(rows, list):
            print(f"\n  --- {hist.get('total')} rows ---")
            for r in rows:
                print(
                    f"  {r.get('id')} ← {r.get('parent')} {str(r.get('kind')):8} {r.get('head', '')}"
                )
            # The digest cuts each row at 120 chars; the full text of every row
            # comes from the store's dump (the harness reads the whole tables).
            tables = (k.send("memory", {"type": "dump"}) or {}).get("tables") or {}
            full = {
                x["row"].get("id"): x["row"]
                for x in tables.get("rows") or []
                if str(x.get("owner", "")).split("|", 1)[-1] == "ai"
            }
            print("\n  --- full rows ---")
            for r in rows:
                row = full.get(r.get("id")) or {}
                print(f"\n  [{r.get('id')} {row.get('role')}]\n{row.get('content', '')}")

        for agent, got in seen.items():
            print(f"\n  {agent}.read -> {got}")
        print(f"  RESULT: {'PASS' if ok else 'FAIL'}")
        verdict(ok, f"{rt} kernel")
        return 0 if ok else 1
    finally:
        k.close()


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1] if len(sys.argv) > 1 else "dialog"))
