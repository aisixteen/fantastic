import { decodeFrame, encodeFrame } from "./frame.ts";
import type { Envelope } from "./frame.ts";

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
// the launch answered. A socket that drops cuts its open calls off (they resolve
// with a `transport_error` refusal), reconnects, and sends every watch again.

/** What the client needs of a WebSocket (the browser's, or a test's fake). */
export interface SocketLike {
  binaryType: string;
  readyState: number;
  send(data: string | ArrayBuffer): void;
  close(): void;
  onopen: ((e: unknown) => void) | null;
  onclose: ((e: unknown) => void) | null;
  onerror: ((e: unknown) => void) | null;
  onmessage: ((e: { data: unknown }) => void) | null;
}

export type SocketFactory = (url: string) => SocketLike;

export interface WsOptions {
  /** the socket URL, `ws://<host>/<canvas>/ws` */
  url: string;
  /** the opened canvas: its emits come without a watch frame */
  canvas: string;
  socket?: SocketFactory;
  /** the first reconnect delay (doubled up to 5 s) */
  retryMs?: number;
}

/** A refusal-shaped answer, as the kernel words one. */
export type Answer = unknown;

/** `ws://<host>/<canvas>/ws` for this page's location. */
export function socketUrl(loc: { protocol: string; host: string }, canvas: string): string {
  return `${loc.protocol === "https:" ? "wss:" : "ws:"}//${loc.host}/${encodeURIComponent(canvas)}/ws`;
}

const OPEN = 1;
const CUT = { error: "the page's socket closed before the answer came", reason: "transport_error", hint: "the page reconnects on its own; send it again" };

/** A reply's data is the ACK of a launched call (its result comes as the settle). */
const isAck = (d: unknown): boolean => {
  const r = d as Record<string, unknown> | null;
  return r !== null && typeof r === "object" && r["status"] === "accepted" && "pid" in r && !("error" in r);
};

export class Ws {
  private readonly o: Required<Pick<WsOptions, "url" | "canvas" | "retryMs">> & { socket: SocketFactory };
  private sock: SocketLike | null = null;
  private n = 0;
  /** A random per-load prefix: the server sends a call's id as the execution's
   *  NAME, and names live kernel-wide, so a counter alone would collide across
   *  tabs and reloads (every load would start at `c1`). */
  private readonly nonce = (() => {
    const b = new Uint8Array(8);
    crypto.getRandomValues(b);
    return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
  })();
  private readonly pending = new Map<string, (data: Answer) => void>();
  private readonly queued: string[] = [];
  private readonly queuedBin: ArrayBuffer[] = [];
  private readonly listeners = new Map<string, Set<(payload: Record<string, unknown>) => void>>();
  private readonly counts = new Map<string, number>();
  private readonly opened = new Set<() => void>();
  private retry: number;
  private closed = false;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(o: WsOptions) {
    const socket = o.socket ?? ((url: string) => new WebSocket(url) as unknown as SocketLike);
    this.o = { url: o.url, canvas: o.canvas, retryMs: o.retryMs ?? 250, socket };
    this.retry = this.o.retryMs;
    this.open();
  }

  /** The opened canvas. */
  get canvas(): string {
    return this.o.canvas;
  }

  private open(): void {
    const s = this.o.socket(this.o.url);
    s.binaryType = "arraybuffer";
    this.sock = s;
    s.onopen = () => {
      this.retry = this.o.retryMs;
      // every watch again (a fresh socket holds none), then what waited for the socket
      for (const [src, c] of this.counts) if (c > 0) s.send(JSON.stringify({ type: "watch", src }));
      for (const f of this.queued.splice(0)) s.send(f);
      for (const f of this.queuedBin.splice(0)) s.send(f);
      this.reread();
    };
    s.onmessage = (e) => this.onFrame(e.data);
    s.onerror = () => {};
    s.onclose = () => {
      if (this.sock !== s) return;
      this.sock = null;
      // the calls in flight are cut off: they resolve as a refusal, never hang
      for (const [, done] of this.pending) done({ ...CUT });
      this.pending.clear();
      if (this.closed) return;
      this.timer = setTimeout(() => {
        this.timer = null;
        if (!this.closed) this.open();
      }, this.retry);
      this.retry = Math.min(this.retry * 2, 5000);
    };
  }

  /** Every open listener: the views read their state again (a reconnect, or events the server dropped). */
  private reread(): void {
    for (const fn of [...this.opened]) {
      try {
        fn();
      } catch (e) {
        console.error("[ws] an open listener threw:", e);
      }
    }
  }

  private send(env: Envelope): void {
    const f = encodeFrame(env);
    if (this.sock !== null && this.sock.readyState === OPEN) this.sock.send(f.data);
    else if (f.binary) this.queuedBin.push(f.data);
    else this.queued.push(f.data);
  }

  private onFrame(raw: unknown): void {
    let msg: Envelope;
    try {
      msg = decodeFrame(raw as string | ArrayBuffer);
    } catch (e) {
      console.error("[ws] a frame did not decode:", (e as Error).message);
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
    const payload = (msg["payload"] ?? {}) as Record<string, unknown>;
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
  call(target: string, payload: Record<string, unknown>): Promise<Answer> {
    return this.sendCall(target, payload);
  }

  /** The person's answer to question `re`: `answer_inquiry` on `person`, sent as the
   *  page's leg under its own line. Never rejects. */
  answer(person: string, re: number, answer: unknown): Promise<Answer> {
    return this.sendCall(person, { type: "answer_inquiry", re, answer });
  }

  /** `run` `argv` on the exec agent `target`, sent as the page's leg
   *  under its own line: the settle's data (`{job_id, status, exit_code, lines}`), or the
   *  refusal. Never rejects. */
  run(target: string, argv: readonly string[]): Promise<Answer> {
    return this.sendCall(target, { type: "run", command: argv[0], args: argv.slice(1) });
  }

  /** The exec agent `target`'s job table now: `status` on it, sent as the
   *  page's leg under its own line (#1002). Never rejects. */
  status(target: string): Promise<Answer> {
    return this.sendCall(target, { type: "status" });
  }

  /** The scheduler `target`'s schedules now: `list` on it, sent as the
   *  page's leg under its own line (#1002). Never rejects. */
  schedules(target: string): Promise<Answer> {
    return this.sendCall(target, { type: "list" });
  }

  /** The kernel's own `reflect` of `target`: what the page hands a
   *  renderer as `ctx.reflect`. `args` are the reflect's own flags. Never rejects. */
  reflect(target: string, args: Record<string, unknown> = {}): Promise<Answer> {
    return this.sendCall(target, { ...args, type: "reflect" });
  }

  private sendCall(target: string, payload: Record<string, unknown>): Promise<Answer> {
    const id = `c${this.nonce}_${++this.n}`;
    return new Promise<Answer>((resolve) => {
      this.pending.set(id, resolve);
      try {
        this.send({ type: "call", target, payload, id });
      } catch (e) {
        this.pending.delete(id);
        resolve({ error: (e as Error).message, reason: "transport_error" });
      }
    });
  }

  /** Every event of agent `src`, until the returned off. Ref-counted: one `watch`
   *  frame per src, one `unwatch` when the last listener goes. The opened canvas
   *  needs no frame (the socket watches it from the start). */
  watch(src: string, fn: (payload: Record<string, unknown>) => void): () => void {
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
      set!.delete(fn);
      if (set!.size === 0) this.listeners.delete(src);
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
  onCanvas(fn: (payload: Record<string, unknown>) => void): () => void {
    return this.watch(this.o.canvas, fn);
  }

  /** Called on every (re)connect: the first open and each one after a drop. */
  onOpen(fn: () => void): () => void {
    this.opened.add(fn);
    return () => this.opened.delete(fn);
  }

  /** End the socket for good (no reconnect). */
  close(): void {
    this.closed = true;
    if (this.timer !== null) clearTimeout(this.timer);
    this.sock?.close();
  }
}
