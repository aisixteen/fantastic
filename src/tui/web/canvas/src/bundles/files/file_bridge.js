import { norm, parentOf, wire } from "./paths.js";
import { WatchLedger } from "./watch_ledger.js";

// THE FILE TREE'S AND THE PREVIEWER'S CLIENT of a file agent (`file_bridge.tools`):
// list, read, read_stream (a picture's and a PDF's bytes) and the live `watch_path`, in the bridge's
// own protocol. On the canvas page it is the renderer's own agent: every call is
// its own verb (`ctx.agent.call`), every `changed` its event (`ctx.agent.on`).

/** The bridge a renderer's file agent is: its own verbs. */
export const agentBridge = (agent) => ({ call: (p) => agent.call(p), gone: () => agent.gone?.() === true });

/** A renderer's file agent's change events (a folder view's too), as a hub's subscription; with the
 *  copies of its `unwatch_path` calls (a watcher hears every call to the agent): another page let go. */
export const agentChanges = (agent) => (fn) =>
  agent.on((ev) => {
    if (ev["type"] === "unwatch_path") fn(ev);
    if (ev["type"] === "changed" || ev["type"] === "added" || ev["type"] === "removed") fn(changeOf(ev));
  });

/** A view's event as a bridge `changed`: a folder's `added|changed|removed` is the
 *  bridge's `added|modified|deleted`, so one hub judges both the same way. */
export function changeOf(ev) {
  if (typeof ev["kind"] === "string") return ev;
  const kind = ev["type"] === "added" ? "added" : ev["type"] === "removed" ? "deleted" : "modified";
  return { ...ev, kind };
}

export const isRefusal = (r) =>
  r !== null && typeof r === "object" && typeof r["error"] === "string";

/** Whether the refusal `r` says that its agent is no more: it may come before the page is told so. */
const noAgent = (r) => r["reason"] === "unknown_agent";

/** A refusal's one line for the screen. */
export const said = (r) => `${r.error}${typeof r["hint"] === "string" ? ` — ${r["hint"]}` : ""}`;

const PAGE_LINES = 2000;
const TRIES = 3;
const CHANGING = (path) => ({ error: `${path} kept changing while it was read`, reason: "changing", hint: "read it again once the writer is done" });
/** The bytes of one `read_stream` call. */
const CHUNK = 1 << 20;

/** The whole text file, paged. The `version` must be one on every page: a file that
 *  changes mid-read is read again, up to `TRIES` times, then said so. */
export async function readAll(b, path) {
  for (let attempt = 0; attempt < TRIES; attempt++) {
    const lines = [];
    let version = null;
    let changed = false;
    let newline = false;
    for (let offset = 0; ; ) {
      const r = (await b.call({ type: "read", path: wire(path), offset, limit: PAGE_LINES }));
      if (isRefusal(r)) return { ok: false, refusal: r };
      const v = String(r["version"] ?? "");
      if (version !== null && v !== version) {
        changed = true;
        break;
      }
      version = v;
      newline = r["newline"] === true;
      const page = Array.isArray(r["lines"]) ? (r["lines"]) : [];
      for (const l of page) lines.push(String(l.text ?? ""));
      if (r["eof"] === true || page.length === 0) break;
      offset += page.length;
    }
    if (changed) continue;
    return { ok: true, text: lines.join("\n") + (newline && lines.length > 0 ? "\n" : ""), version: version ?? "" };
  }
  return { ok: false, refusal: CHANGING(path) };
}

/** The chunks of a file asked for at once. */
const AT_ONCE = 4;

/** The whole file's bytes (`read_stream`): the first chunk says the size, the rest are asked for together,
 *  `AT_ONCE` at a time. A file over `max` bytes is refused with its `size` before a second chunk is asked for. */
export async function readBytes(b, path, max) {
  const read = async (offset) => {
    const r = await b.call({ type: "read_stream", path: wire(path), offset, length: CHUNK });
    if (!isRefusal(r) && !(r["bytes"] instanceof Uint8Array)) return { error: `read_stream ${path}: the chunk is not bytes`, reason: "bad_reply" };
    return r;
  };
  for (let attempt = 0; attempt < TRIES; attempt++) {
    const first = await read(0);
    if (isRefusal(first)) return { ok: false, refusal: first };
    const size = Number(first["size"]), step = first["bytes"].length;
    if (size > max) return { ok: false, refusal: { error: `${path} is ${size} bytes; the previewer reads at most ${max}`, reason: "too_large", size } };
    const chunks = [first["bytes"]], rest = [];
    if (first["eof"] !== true && step > 0) for (let at = step; at < size; at += step) rest.push(at);
    while (rest.length > 0) {
      const got = await Promise.all(rest.splice(0, AT_ONCE).map(read));
      const refusal = got.find(isRefusal);
      if (refusal !== undefined) return { ok: false, refusal };
      chunks.push(...got.map((r) => r["bytes"]));
    }
    // a file written meanwhile is another length: it is read again
    if (chunks.reduce((n, c) => n + c.length, 0) !== size) continue;
    const bytes = new Uint8Array(size);
    let at = 0;
    for (const c of chunks) {
      bytes.set(c, at);
      at += c.length;
    }
    return { ok: true, bytes };
  }
  return { ok: false, refusal: CHANGING(path) };
}

// ─── WATCHES, ref-counted for the whole page ────────────────────────────────

export class WatchHub {
  ledger = new WatchLedger();
  subs = new Map();
  arming = new Map();
  pending = new Map();
  off = null;

  bridge;
  subscribe;
  onReconnect;

  /** `onReconnect(fn) -> off`: the page's (a restarted kernel holds no watch any more). */
  constructor(bridge, subscribe, onReconnect = () => () => {}) {
    this.bridge = bridge;
    this.subscribe = subscribe;
    this.onReconnect = onReconnect;
  }

  /** Every path held on the bridge by this page. */
  held() {
    return this.ledger.held();
  }

  /** `owner` follows `path`: a folder reports its entries, a file reports itself. A refusal
   *  (the bridge's, or no such path) is thrown, with the hold already let go. */
  async hold(path, owner, fn) {
    const p = norm(path);
    let mine = this.subs.get(owner);
    if (mine === undefined) this.subs.set(owner, (mine = new Map()));
    mine.set(p, fn);
    if (this.off === null) {
      const offs = [this.subscribe((ev) => this.onEvent(ev)), this.onReconnect(() => this.held().forEach((h) => void this.again(h)))];
      this.off = () => offs.forEach((off) => off());
    }
    const act = this.ledger.acquire(p, owner);
    try {
      if (act === "watch") {
        const arm = this.arm(p);
        this.arming.set(p, arm);
        await arm;
      } else {
        await this.arming.get(p); // another cell is arming it: share its outcome
      }
    } catch (e) {
      this.unhold(p, owner, false); // nothing was armed: nothing to tell the bridge
      throw e;
    } finally {
      if (act === "watch") this.arming.delete(p);
    }
  }

  async arm(p) {
    const r = await this.bridge.call({ type: "watch_path", path: wire(p) });
    if (isRefusal(r)) throw Object.assign(new Error(`watch ${p || "."}: ${said(r)}`), { gone: noAgent(r) });
  }

  /** The bridge let go of `p`, still held here: it is watched again, then its holders, told `watched`, read what they missed. */
  async again(p) {
    const arm = this.arm(p);
    this.arming.set(p, arm);
    await arm.catch((e) => {
      // let go meanwhile, or the agent went with its watches: nothing here is unwatched
      if (this.ledger.held().includes(p) && !e.gone && this.bridge.gone?.() !== true) console.error(`[files] ${e.message}`);
    });
    if (this.arming.get(p) === arm) this.arming.delete(p);
    this.tell(p, { path: p, kind: "watched" });
  }

  /** Remove `owner`'s hold on `p` from the books; the bridge is told when it was the last. */
  unhold(p, owner, tell) {
    this.subs.get(owner)?.delete(p);
    if (this.subs.get(owner)?.size === 0) this.subs.delete(owner);
    if (this.ledger.release(p, owner) === "unwatch" && tell) void this.disarm(p);
    this.settle();
  }

  async disarm(p) {
    if (this.bridge.gone?.() === true) return; // the agent went with its watches
    // a watch still in flight lands first: the unwatch is sent after it, never before
    await this.arming.get(p)?.catch(() => {});
    if (this.bridge.gone?.() === true) return;
    if (this.ledger.held().includes(p)) return; // held again meanwhile: its watch stays
    const r = await this.bridge.call({ type: "unwatch_path", path: wire(p) });
    if (isRefusal(r) && !noAgent(r)) console.error(`[files] unwatch ${p || "."}: ${said(r)}`);
  }

  /** The events source ends with the last hold. */
  settle() {
    if (this.ledger.held().length === 0 && this.off !== null) {
      this.off();
      this.off = null;
    }
  }

  drop(path, owner) {
    this.unhold(norm(path), owner, true);
  }

  dropAll(owner) {
    for (const p of this.ledger.releaseAll(owner)) void this.disarm(p);
    this.subs.delete(owner);
    this.settle();
  }

  onEvent(ev) {
    if (typeof ev["path"] !== "string") return;
    const path = norm(ev["path"]);
    // the bridge holds one watch for this view on every page: let go by another, it is this page's to send again
    if (ev["type"] === "unwatch_path") {
      if (this.ledger.held().includes(path)) void this.again(path);
      return;
    }
    // events for one path within a tick are one: the last kind stands
    const first = this.pending.size === 0;
    this.pending.set(path, { path, kind: String(ev["kind"] ?? "modified") });
    if (first) queueMicrotask(() => this.flush());
  }

  flush() {
    const batch = [...this.pending.values()];
    this.pending.clear();
    for (const c of batch) {
      const parent = parentOf(c.path);
      this.tell(c.path, c);
      if (parent !== c.path) this.tell(parent, c);
    }
  }

  /** The holders of `held` hear the change `c`. */
  tell(held, c) {
    for (const mine of [...this.subs.values()]) {
      const fn = mine.get(held);
      if (fn === undefined) continue;
      try {
        fn(c);
      } catch (e) {
        console.error("[files] a change handler threw:", e);
      }
    }
  }
}
