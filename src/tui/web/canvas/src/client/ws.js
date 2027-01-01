import { decodeFrame, encodeFrame } from "./frame.js";

// THE PAGE'S ONE SOCKET to the opened canvas: `ws://<host>/<canvas>/ws`. The page
// calls an agent's own verbs directly (a renderer's and the frame's calls, and the
// plain `reflect` read once per renderer, handed in as `ctx.reflect`), each judged by
// the page leg's line on its target.
//
//   C→S {type:"call", target, payload:{type, …args}, id}
//   S→C {type:"reply", id, data}            data = the ACK {pid, status:"accepted"},
//                                            or a refusal at launch (the whole answer)
//   S→C {type:"event", payload:{type:"settle", re:id, status, data}}   the result
//   C→S {type:"watch"|"unwatch", src}
//   S→C {type:"event", payload:{type:"events_dropped"}}   live events were dropped (a slow
//                                            reader): the views read their state again
//   S→C {type:"event", src, payload}        an event of a watched agent; the canvas's
//                                            own emits arrive this way (auto-watch)
//
// Everything is async: `call` resolves with the settle's data, or with the refusal
// the launch answered. A socket that drops cuts off the calls it carried (they resolve
// with a `transport_error` refusal), reconnects, and sends every watch again; a call made
// while there is no socket waits for the next one.
//
// A LINE CAN DIE WITH NOBODY CLOSING THE SOCKET (a stalled tunnel, a computer that slept): the
// page would show the last state it had for good. So a page that heard nothing for a while asks
// the canvas for its `reflect`, and when nothing at all comes back it takes a new socket, which
// reads the state again (#1517). Each socket given up doubles the patience with the next, so a
// slow line that carries one large answer is not cut again and again; an answer resets it.

/** `ws://<host>/<canvas>/ws` for this page's location. */
export function socketUrl(loc, canvas) {
  return `${loc.protocol === "https:" ? "wss:" : "ws:"}//${loc.host}/${encodeURIComponent(canvas)}/ws`;
}

const OPEN = 1;
/** A silence this long is asked about; an answer may take this long before the socket is given up. */
const QUIET_MS = 15000;
const PATIENCE_MS = 10000;
const CUT = { error: "the page's socket closed before the answer came", reason: "transport_error", hint: "the page reconnects on its own; send it again" };

/** A reply the page reads again on its next (re)connect, never a refusal to show: the socket
 *  closed before the answer came (`transport_error`), or the kernel is shutting down
 *  (`draining`), so the socket closes next and the reconnect reads it again. */
export const readAgain = (r) => r !== null && typeof r === "object" && (r["reason"] === "transport_error" || r["reason"] === "draining");

/** An answer that never came, and comes with the next (re)connect: the socket closed first, or the kernel is shutting
 *  down. Unlike `readAgain` it is no `transport_error` an agent answered itself (a disk that refused): that one is said. */
export const wasCut = (r) => r !== null && typeof r === "object" && (r["error"] === CUT.error || r["reason"] === "draining");

/** A reply's data is the ACK of a launched call (its result comes as the settle). */
const isAck = (d) => {
  const r = d;
  return r !== null && typeof r === "object" && r["status"] === "accepted" && "pid" in r && !("error" in r);
};

export class Ws {
  o;
  sock = null;
  n = 0;
  /** the calls a socket carries: id -> their resolve */
  pending = new Map();
  /** the calls no socket carried yet, in order: {id, data, done} */
  queued = [];
  listeners = new Map();
  counts = new Map();
  opened = new Set();
  retry;
  closed = false;
  timer = null;
  /** when the last frame came (or the socket was asked for) */
  heard = 0;
  /** since when an answer is waited for, or null */
  asked = null;
  patience;
  pulse = null;
  wake = () => this.beat(true);

  constructor(o) {
    const socket = o.socket ?? ((url) => new WebSocket(url));
    this.o = { url: o.url, canvas: o.canvas, retryMs: o.retryMs ?? 250, quietMs: o.quietMs ?? QUIET_MS, patienceMs: o.patienceMs ?? PATIENCE_MS, socket };
    this.retry = this.o.retryMs;
    this.patience = this.o.patienceMs;
    this.open();
    this.pulse = setInterval(() => this.beat(), this.o.quietMs / 3);
    this.pulse?.unref?.(); // never what keeps a program running
    globalThis.document?.addEventListener?.("visibilitychange", this.wake);
  }

  /** Is the line alive? Asks after a silence (at once when the page comes back to sight), and
   *  takes a new socket when nothing came back in time. */
  beat(back = false) {
    const s = this.sock;
    if (s === null || (back && globalThis.document?.hidden)) return;
    const now = Date.now();
    if (this.asked !== null) {
      if (now - this.asked < this.patience) return;
      this.patience = Math.min(this.patience * 2, 8 * this.o.patienceMs);
      console.warn("[ws] the line went silent; taking a new socket");
      this.lost(s);
      s.close();
      return;
    }
    if (s.readyState !== OPEN) this.asked = this.heard; // still connecting: the same patience
    else if (back || now - this.heard >= this.o.quietMs) {
      this.asked = now;
      // the canvas's fixed list: an answer that reads no agent (its reflect walks the tree)
      void this.sendCall(this.o.canvas, { type: "presets" }).then((a) => {
        if (!wasCut(a)) this.patience = this.o.patienceMs;
      });
    }
  }

  /** The opened canvas. */
  get canvas() {
    return this.o.canvas;
  }

  open() {
    const s = this.o.socket(this.o.url);
    s.binaryType = "arraybuffer";
    this.sock = s;
    this.heard = Date.now();
    this.asked = null;
    s.onopen = () => {
      this.heard = Date.now();
      this.asked = null;
      this.retry = this.o.retryMs;
      // every watch again (a fresh socket holds none), then what waited for the socket
      for (const [src, c] of this.counts) if (c > 0) s.send(JSON.stringify({ type: "watch", src }));
      for (const c of this.queued.splice(0)) this.carry(s, c);
      this.reread();
    };
    s.onmessage = (e) => {
      if (this.sock !== s) return; // given up: the new socket reads the state
      this.heard = Date.now();
      this.asked = null;
      this.onFrame(e.data);
    };
    s.onerror = () => {};
    s.onclose = () => this.lost(s);
  }

  /** Socket `s` is gone: what it carried is cut off, and the next one is opened after the pause. */
  lost(s) {
    if (this.sock !== s) return;
    this.sock = null;
    // the calls it carried are cut off: they resolve as a refusal, never hang
    for (const [, done] of this.pending) done({ ...CUT });
    this.pending.clear();
    if (this.closed) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      if (!this.closed) this.open();
    }, this.retry);
    this.retry = Math.min(this.retry * 2, 5000);
  }

  /** Every open listener: the views read their state again (a reconnect, or events the server dropped). */
  reread() {
    for (const fn of [...this.opened]) {
      try {
        fn();
      } catch (e) {
        console.error("[ws] an open listener threw:", e);
      }
    }
  }

  /** Socket `s` takes call `c`: from now a drop cuts it off. */
  carry(s, c) {
    this.pending.set(c.id, c.done);
    s.send(c.data);
  }

  onFrame(raw) {
    let msg;
    try {
      msg = decodeFrame(raw);
    } catch (e) {
      console.error("[ws] a frame did not decode:", e.message);
      return;
    }
    const type = msg["type"];
    if (type === "reply" || type === "error") {
      const id = String(msg["id"]);
      const done = this.pending.get(id);
      if (done === undefined) return;
      const data = type === "reply" ? msg["data"] : { error: String(msg["error"] ?? "error"), reason: String(msg["reason"] ?? "transport_error") };
      if (type === "reply" && isAck(data)) return; // launched: the settle carries the result
      this.pending.delete(id);
      done(data ?? null);
      return;
    }
    if (type !== "event") return;
    const payload = (msg["payload"] ?? {});
    const src = msg["src"];
    if (src === undefined || src === null) {
      if (payload["type"] === "events_dropped") {
        // the socket's queue overflowed and live events were dropped: re-read, as on a reconnect
        console.warn("[ws] the server dropped live events; reading state again");
        this.reread();
        return;
      }
      if (payload["type"] !== "settle") return;
      const id = String(payload["re"]);
      const done = this.pending.get(id);
      if (done === undefined) return;
      this.pending.delete(id);
      done(payload["data"] ?? null);
      return;
    }
    for (const fn of [...(this.listeners.get(String(src)) ?? [])]) {
      try {
        fn(payload);
      } catch (e) {
        console.error(`[ws] a listener of ${String(src)} threw:`, e);
      }
    }
  }

  /** `target`'s own verb `payload.type` with its arguments ({type, …}): the settle's data,
   *  or the refusal the launch answered. Never rejects. */
  call(target, payload) {
    return this.sendCall(target, payload);
  }

  /** `run` `argv` on the exec agent `target`, sent as the page's leg
   *  under its own line: the settle's data (`{job_id, status, exit_code, lines}`), or the
   *  refusal. Never rejects. */
  run(target, argv) {
    return this.sendCall(target, { type: "run", command: argv[0], args: argv.slice(1) });
  }

  /** The exec agent `target`'s job table now: `status` on it, sent as the
   *  page's leg under its own line (#1002); with `jobId`, that one job's full row (#1290).
   *  Never rejects. */
  status(target, jobId) {
    return this.sendCall(target, typeof jobId === "number" ? { type: "status", job_id: jobId } : { type: "status" });
  }

  /** The exec agent `target`'s monitors now: `monitors` on it, sent as the page's leg
   *  under its own line (#1290). Never rejects. */
  monitors(target) {
    return this.sendCall(target, { type: "monitors" });
  }

  /** The scheduler `target`'s schedules now: `list` on it, sent as the
   *  page's leg under its own line (#1002). Never rejects. */
  schedules(target) {
    return this.sendCall(target, { type: "list" });
  }

  /** The kernel's own `reflect` of `target`: what the page hands a
   *  renderer as `ctx.reflect`. `args` are the reflect's own flags. Never rejects. */
  reflect(target, args = {}) {
    return this.sendCall(target, { ...args, type: "reflect" });
  }

  sendCall(target, payload) {
    const id = `c${++this.n}`;
    return new Promise((resolve) => {
      try {
        const c = { id, data: encodeFrame({ type: "call", target, payload, id }).data, done: resolve };
        if (this.sock !== null && this.sock.readyState === OPEN) this.carry(this.sock, c);
        else this.queued.push(c);
      } catch (e) {
        this.pending.delete(id);
        resolve({ error: e.message, reason: "transport_error" });
      }
    });
  }

  /** Every event of agent `src`, until the returned off. Ref-counted: one `watch`
   *  frame per src, one `unwatch` when the last listener goes. The opened canvas
   *  needs no frame (the socket watches it from the start). */
  watch(src, fn) {
    let set = this.listeners.get(src);
    if (set === undefined) this.listeners.set(src, (set = new Set()));
    set.add(fn);
    const own = src === this.o.canvas;
    if (!own) {
      const c = (this.counts.get(src) ?? 0) + 1;
      this.counts.set(src, c);
      if (c === 1 && this.sock !== null && this.sock.readyState === OPEN) this.sock.send(JSON.stringify({ type: "watch", src }));
    }
    let on = true;
    return () => {
      if (!on) return;
      on = false;
      set.delete(fn);
      if (set.size === 0) this.listeners.delete(src);
      if (own) return;
      const c = (this.counts.get(src) ?? 1) - 1;
      if (c > 0) {
        this.counts.set(src, c);
        return;
      }
      this.counts.delete(src);
      if (this.sock !== null && this.sock.readyState === OPEN) this.sock.send(JSON.stringify({ type: "unwatch", src }));
    };
  }

  /** The opened canvas's own emits (`frame`, `redraw`, `drop`, `canvas`). */
  onCanvas(fn) {
    return this.watch(this.o.canvas, fn);
  }

  /** Called on every (re)connect: the first open and each one after a drop. */
  onOpen(fn) {
    this.opened.add(fn);
    return () => this.opened.delete(fn);
  }

  /** End the socket for good (no reconnect). */
  close() {
    this.closed = true;
    if (this.timer !== null) clearTimeout(this.timer);
    clearInterval(this.pulse);
    globalThis.document?.removeEventListener?.("visibilitychange", this.wake);
    this.sock?.close();
    // no socket comes any more for what waited for one
    for (const c of this.queued.splice(0)) c.done({ ...CUT });
  }
}
