// A LINE OF A FIXED SPEED under the page's file reads, in its own time: a request takes half a round
// trip, an answer waits behind everything the other side already sends (one socket, one order), then
// takes its bytes' time and the other half. `performance.now` is this line's clock while it runs.

/** One turn of the event loop: every promise that can settle has. */
const tick = () => new Promise((r) => setImmediate(r));

export class SlowLine {
  now = 0;
  /** the bytes sent to the page, and when the line is free again */
  sent = 0;
  free = 0;
  #events = [];

  /** `rtt` in ms, `speed` in MB a second. */
  constructor(t, { rtt, speed }) {
    this.rtt = rtt;
    this.perMs = speed * 1000;
    t.mock.method(performance, "now", () => this.now);
  }

  at(when, fn) {
    this.#events.push({ when, fn });
  }

  /** The answer of `of()` (read when the request arrives), `size(answer)` bytes long. */
  call(of, size) {
    return new Promise((done) => {
      this.at(this.now + this.rtt / 2, async () => {
        const answer = await of();
        const bytes = size(answer);
        this.sent += bytes;
        this.free = Math.max(this.free, this.now) + bytes / this.perMs;
        this.at(this.free + this.rtt / 2, () => done(answer));
      });
    });
  }

  /** Runs until `work` is done: its result, how long it took, and the longest that another small call, made every 20 ms
   *  meanwhile, waited over its round trip. */
  async run(work) {
    const from = this.now;
    let over = false, waited = 0, took = 0, out = 0;
    const result = Promise.resolve(work).then((r) => ((over = true), (took = this.now - from), r));
    const ask = () => {
      if (over) return;
      const asked = this.now;
      out += 1;
      void this.call(() => null, () => 100).then(() => ((out -= 1), (waited = Math.max(waited, this.now - asked - this.rtt))));
      this.at(this.now + 20, ask);
    };
    ask();
    await this.drain(() => over && out === 0);
    return { result: await result, took: Math.round(took), waited: Math.round(waited) };
  }

  /** Every event in its order, until `done()` or none is left. */
  async drain(done = () => false) {
    await tick();
    while (this.#events.length > 0 && !done()) {
      const next = this.#events.reduce((a, b) => (b.when < a.when ? b : a));
      this.#events.splice(this.#events.indexOf(next), 1);
      this.now = Math.max(this.now, next.when);
      next.fn();
      await tick();
    }
  }
}

/** A file bridge over `line` whose files are bytes (`files`: path → Uint8Array): `read_stream`, and any watch. */
export function bytesOver(line, files) {
  const calls = [];
  const call = (p) => {
    calls.push(p);
    return line.call(
      () => {
        const all = files[p.path];
        if (p.type !== "read_stream") return { ok: true };
        if (all === undefined) return { error: "no such file", reason: "not_found" };
        const bytes = all.slice(p.offset, p.offset + p.length);
        return { bytes, size: all.length, eof: p.offset + bytes.length >= all.length };
      },
      (r) => 200 + (r.bytes?.length ?? 0),
    );
  };
  return { call, calls };
}

/** `n` bytes in which every place has its own value next to its neighbours': a piece lost or out of place shows. */
export function numbered(n) {
  const a = new Uint8Array(n);
  for (let i = 0; i < n; i++) a[i] = (i ^ (i >> 8) ^ (i >> 16)) & 255;
  return a;
}
