"""fantastic_agent — the reference helper a py_agent program imports (stdlib only).

Copy this file next to the program in its bundle folder:

    import fantastic_agent as fa

    def search(p):                       # p = the call's payload: {"type": "search", ...}
        hits = ...
        fa.emit({"type": "progress", "found": len(hits)})   # an event on this agent
        return {"hits": hits}             # the answer; a refusal is {"error", "reason"?, "hint"?}

    fa.serve({"search": search})         # says hello with these verbs, then answers calls

THE WEB SIDE: an agent whose record names a `renderer` (an ES module in its
`folder`, e.g. `renderer: renderer.js`) is drawn by it in the page. The renderer's
`ctx.agent.call(payload)` calls the program's own verb `payload["type"]`, answered by
its handler like any call; `ctx.agent.on(fn)` sees every `fa.emit`.

    // renderer.js
    export function mount(ctx) {
      ctx.body.innerHTML = '<button>count</button><pre></pre>';
      const out = ctx.body.querySelector("pre");
      ctx.body.querySelector("button").onclick = async () =>
        out.textContent = JSON.stringify(await ctx.agent.call({type: "count"}));
      return ctx.agent.on((ev) => { if (ev.type === "count") out.textContent = ev.count; });
    }

    # agent.py
    def count(p):                        # p = the renderer's payload: {"type": "count", ...}
        fa.emit({"type": "count", "count": 1})
        return {"count": 1}

    fa.serve({"search": search, "count": count})   # and `count` in the record's `verbs`

A handler validates its own payload: everything in one page is trusted, so any
renderer there can call it.

The renderer's ctx also holds `ctx.reflect` (this agent's reflect, read by the page
before mount; `ctx.agent.reflect()` reads it again) and `ctx.fit({max_width?})`
(sizes the frame to what the body draws). Two common shapes, each a py_agent:

    // a GL cell: its gl source runs in the page's ONE shared scene
    export function mount(ctx) {
      return ctx.page.gl(ctx, "scene.add(new THREE.Mesh(new THREE.BoxGeometry(4,4,4)));");
    }

    // a URL preview: the renderer holds the iframe (a site that forbids framing will not show)
    export function mount(ctx) {
      ctx.body.innerHTML = '<iframe style="width:100%;height:100%;border:0"></iframe>';
      ctx.agent.call({type: "url"}).then((r) => ctx.body.firstChild.src = r.url);
    }

`fa.send(target, payload)` calls another agent AS this agent (its grants decide) and
returns the answer. Calls run on worker threads, so a handler may itself `send`:
`serve(handlers)` runs one at a time, in order; `serve(handlers, concurrency=N)` runs up
to N at once (each answered by its own rid), so a long verb does not hold the others
back — handlers then guard any state they share. The kernel closing the channel ends
the program.

`fa.watch(src, handler)` subscribes to the events of agent `src` (gated like a send:
a refusal arrives as the handler's first payload, `{"error", ...}`, and nothing is
registered); `handler(payload)` runs for each, in order, on one events thread.
`fa.unwatch(src)` stops it. Events arrive once `serve` runs.

Wire: frames `[4-byte BE length | kind | body]` on the inherited fd FANTASTIC_CTRL_FD —
kind `T` UTF-8 JSON, kind `B` the io_bridge binary frame `[4-byte BE H | H-byte JSON
header | raw body]` (header `_binary_path` names where the raw body belongs).
"""

from __future__ import annotations

import json
import os
import queue
import socket
import struct
import threading
import traceback

SELF_ID = os.environ.get("FANTASTIC_SELF_ID")
MAX_FRAME = 16 * 1024 * 1024

_sock = socket.socket(fileno=int(os.environ["FANTASTIC_CTRL_FD"]))
_wlock = threading.Lock()
_pending: dict = {}
_rid = [0]
_watchers: dict = {}
_events: queue.Queue = queue.Queue()


def _int64(digits: str) -> int:
    n = int(digits)
    if not -(2**63) <= n < 2**63:
        raise ValueError(f"integer {digits} is outside int64")
    return n


def _write(obj: dict) -> None:
    # raises here for what the kernel cannot read: it skips such a frame without a word
    text = json.dumps(obj, allow_nan=False, ensure_ascii=False)
    json.loads(text, parse_int=_int64)
    data = b"T" + text.encode("utf-8")
    if len(data) > MAX_FRAME:
        raise ValueError("fantastic_agent: frame exceeds 16 MiB — stream it in chunks")
    with _wlock:
        _sock.sendall(struct.pack(">I", len(data)) + data)


def _read_exact(n: int) -> bytes | None:
    buf = b""
    while len(buf) < n:
        chunk = _sock.recv(n - len(buf))
        if not chunk:
            return None
        buf += chunk
    return buf


def _unframe(body: bytes) -> dict:
    if body[:1] == b"B":
        (hl,) = struct.unpack(">I", body[1:5])
        msg = json.loads(body[5 : 5 + hl].decode("utf-8"))
        path = msg.pop("_binary_path", None)
        if path:
            node = msg
            for step in path[:-1]:
                node = node[step]
            node[path[-1]] = body[5 + hl :]
        return msg
    return json.loads(body[1:].decode("utf-8"))


def send(target: str, payload: dict | None = None):
    """Call `target` as this agent; returns its answer."""
    with _wlock:
        _rid[0] += 1
        rid = str(_rid[0])
    q: queue.Queue = queue.Queue()
    _pending[rid] = q
    _write({"op": "send", "rid": rid, "target": target, "payload": payload or {}})
    return q.get().get("data")


def emit(payload: dict) -> None:
    """An event on this agent's inbox — its watchers see it, and so does the
    renderer's `ctx.agent.on`."""
    _write({"op": "emit", "payload": payload})


def watch(src: str, handler) -> None:
    """Run `handler(payload)` for every event of agent `src`, in order, on the
    events thread (a refusal of the watch is its first payload)."""
    _watchers[src] = handler
    _write({"op": "watch", "src": src})


def unwatch(src: str) -> None:
    """Stop watching agent `src`."""
    _watchers.pop(src, None)
    _write({"op": "unwatch", "src": src})


def _events_loop() -> None:
    while True:
        m = _events.get()
        fn = _watchers.get(m.get("src"))
        if fn is None:
            continue
        try:
            fn(m.get("payload"))
        except Exception:  # noqa: BLE001 — one handler's raise ends nothing
            traceback.print_exc()


def serve(handlers: dict, concurrency: int = 1) -> None:
    """Say hello with `handlers`' verbs, then answer every call until the kernel
    closes the channel (the renderer's `ctx.agent.call(payload)` among them), up to
    `concurrency` at once."""
    if concurrency < 1:
        raise ValueError("fantastic_agent: concurrency is at least 1")
    _write({"op": "hello", "verbs": sorted(handlers)})
    calls: queue.Queue = queue.Queue()

    def _worker() -> None:
        while True:
            m = calls.get()
            payload = m.get("payload") or {}
            fn = handlers.get(payload.get("type"))
            missing = f"no verb {payload.get('type')!r}"
            answer = {"op": "result", "rid": m.get("rid")}
            if fn is None:
                _write({**answer, "result": {"error": missing, "reason": "unhandled"}})
                continue
            try:
                _write({**answer, "result": fn(payload)})
            except Exception as e:  # noqa: BLE001 — the raise is the answer
                traceback.print_exc()
                error = f"{payload.get('type')} raised {type(e).__name__}: {e}"
                # a file name that is not UTF-8 in it is no text
                error = error.encode("utf-8", "replace").decode("utf-8")
                _write({**answer, "result": {"error": error}})

    for _ in range(concurrency):
        threading.Thread(target=_worker, daemon=True).start()
    threading.Thread(target=_events_loop, daemon=True).start()
    while True:
        head = _read_exact(4)
        if head is None:
            break
        (n,) = struct.unpack(">I", head)
        body = _read_exact(n)
        if body is None:
            break
        try:
            m = _unframe(body)
        except (ValueError, KeyError, IndexError, struct.error):
            continue
        op = m.get("op")
        if op == "call":
            calls.put(m)
        elif op == "event":
            _events.put(m)
        elif op == "reply":
            q = _pending.pop(m.get("rid"), None)
            if q is not None:
                q.put(m)
    os._exit(0)  # the kernel is gone
