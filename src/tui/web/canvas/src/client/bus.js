// THE PAGE BUS: renderers of one page talk to each
// other here, and tabs of the same canvas hear each other.
//
//   bus.post(topic, data, {to?})   bus.on(topic, fn) -> off
//
// - In the page, delivery is BY REFERENCE (ArrayBuffer, typed arrays, AudioNode,
//   MediaStream pass as they are), one microtask after the post. A listener that
//   throws is logged and skipped; the others still get it.
// - `to` names one renderer (an agent id): only that renderer's listeners get it.
// - Across tabs of ONE canvas, `BroadcastChannel("fantastic:canvas:<id>")` carries a
//   structured clone. A message that cannot be cloned (a live object) stays in the
//   page. A tab drops its own echoes (a per-load nonce).
// - The kernel never sees the bus; nothing on it persists.

/** The channel a canvas's tabs share. */
export const channelName = (canvas) => `fantastic:canvas:${canvas}`;

const browserChannel = (name) => (typeof BroadcastChannel === "function" ? (new BroadcastChannel(name)) : null);

export class Bus {
  canvas;
  nonce;
  topics = new Map();
  chan;

  constructor(canvas, o = {}) {
    this.canvas = canvas;
    this.nonce = o.nonce ?? Math.random().toString(36).slice(2) + Date.now().toString(36);
    this.chan = (o.channel ?? browserChannel)(channelName(canvas));
    if (this.chan !== null) {
      this.chan.onmessage = (e) => {
        const m = e.data;
        if (m === null || typeof m !== "object" || typeof m.topic !== "string") return;
        if (m.nonce === this.nonce) return; // our own echo
        this.deliver(m.topic, m.data, m.to, m.from, true);
      };
    }
  }

  /** Post `data` on `topic`: in this page by reference, to the other tabs as a copy. */
  post(topic, data, opts = {}) {
    const to = opts.to ?? null;
    const from = opts.from ?? null;
    this.deliver(topic, data, to, from, false);
    if (this.chan === null) return;
    try {
      this.chan.postMessage({ nonce: this.nonce, topic, data, to, from });
    } catch {
      // a live object (AudioNode, MediaStream) cannot be cloned: it stays in this page
    }
  }

  /** Hear `topic`. `owner`: the renderer the listener belongs to (a `to` names it). */
  on(topic, fn, owner = null) {
    let set = this.topics.get(topic);
    if (set === undefined) this.topics.set(topic, (set = new Set()));
    const e = { fn, owner };
    set.add(e);
    return () => {
      set.delete(e);
      if (set.size === 0) this.topics.delete(topic);
    };
  }

  /** The bus as renderer `id` uses it. */
  scoped(id) {
    return {
      post: (topic, data, opts = {}) => this.post(topic, data, { ...opts, from: id }),
      on: (topic, fn) => this.on(topic, fn, id),
    };
  }

  deliver(topic, data, to, from, remote) {
    const set = this.topics.get(topic);
    if (set === undefined) return;
    const targets = [...set].filter((e) => to === null || e.owner === to);
    if (targets.length === 0) return;
    queueMicrotask(() => {
      for (const e of targets) {
        if (!set.has(e)) continue; // it went off meanwhile
        try {
          e.fn(data, from, remote);
        } catch (err) {
          console.error(`[bus] a listener of ${topic} threw:`, err);
        }
      }
    });
  }

  close() {
    this.chan?.close();
    this.topics.clear();
  }
}
