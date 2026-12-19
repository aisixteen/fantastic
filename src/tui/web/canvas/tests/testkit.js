// THE VIEW-MODELS' TEST KIT (#1100, #923): the services a view-model takes through its
// constructor, faked, so a unit drives a view-model with no DOM, no socket and no clock. Every
// test builds a fresh view-model with fresh fakes: nothing here is shared between tests.
//
//   fakeKernel({ replies })   the page's calls (`call`, `reflect`, `watch`, `answer`, `status`,
//                             `schedules`), recorded; replies come from `replies[type]` (a value,
//                             or fn(target, payload)), or are held until `resolve`/`reject`
//   fakeAgent(kernel, id)     ctx.agent for agent `id` over that kernel (call, reflect, on)
//   fakePage()                ctx.page's onReconnect, held; reconnect() is the socket coming back
//   fakeClock(start)          now(), setTimeout/clearTimeout, setInterval/clearInterval; tick(ms)
//   memoryStorage()           getItem / setItem / removeItem / clear, like localStorage

/** A reply the fake kernel holds until the test settles it. */
class Held {
  constructor(target, payload) {
    this.target = target;
    this.payload = payload;
    this.promise = new Promise((res, rej) => {
      this.resolve = res;
      this.reject = rej;
    });
  }
}

export function fakeKernel({ replies = {} } = {}) {
  const calls = [];
  const held = [];
  const ears = new Map();
  const answer = (target, payload) => {
    const r = replies[payload.type];
    if (r === undefined) {
      const h = new Held(target, payload);
      held.push(h);
      return h.promise;
    }
    return Promise.resolve(typeof r === "function" ? r(target, payload) : structuredClone(r));
  };
  const kernel = {
    /** every call made, in order: {target, payload} */
    calls,
    /** the calls still waiting for the test to settle them */
    held,
    call(target, payload) {
      calls.push({ target, payload });
      return answer(target, payload);
    },
    reflect(target, args = {}) {
      const payload = { type: "reflect", ...args };
      calls.push({ target, payload });
      return answer(target, payload);
    },
    answer(person, re, a) {
      return kernel.call(person, { type: "answer_inquiry", re, answer: a });
    },
    status(target) {
      return kernel.call(target, { type: "status" });
    },
    schedules(target) {
      return kernel.call(target, { type: "list" });
    },
    watch(src, fn) {
      if (!ears.has(src)) ears.set(src, new Set());
      ears.get(src).add(fn);
      return () => ears.get(src)?.delete(fn);
    },
    /** agent `src` emits `payload`: every watch on it hears it */
    emit(src, payload) {
      for (const fn of [...(ears.get(src) ?? [])]) fn(payload);
    },
    /** how many watches are open on `src` */
    watching(src) {
      return ears.get(src)?.size ?? 0;
    },
    /** the payloads sent to `target` (of `type`, when given) */
    sent(target, type) {
      return calls.filter((c) => c.target === target && (type === undefined || c.payload.type === type)).map((c) => c.payload);
    },
    /** settle the oldest held call of `type` with `value` */
    resolve(type, value) {
      const i = held.findIndex((h) => h.payload.type === type);
      if (i < 0) throw new Error(`fakeKernel: no held call of type ${type}`);
      const [h] = held.splice(i, 1);
      h.resolve(value);
    },
  };
  return kernel;
}

/** ctx.agent for agent `id`, over a fake kernel. */
export function fakeAgent(kernel, id) {
  return {
    call: (payload) => kernel.call(id, payload),
    reflect: (args) => kernel.reflect(id, args),
    on: (fn) => kernel.watch(id, fn),
  };
}

/** ctx.page's `onReconnect`: `reconnect()` calls every listener, as the page's socket coming back does. */
export function fakePage() {
  const ears = new Set();
  return {
    onReconnect(fn) {
      ears.add(fn);
      return () => ears.delete(fn);
    },
    /** the page's socket came back (or the server dropped live events) */
    reconnect() {
      for (const fn of [...ears]) fn();
    },
    /** how many reconnect listeners are open */
    listening: () => ears.size,
  };
}

export function fakeClock(start = 0) {
  let now = start;
  let seq = 0;
  const timers = new Map();
  const clock = {
    now: () => now,
    setTimeout(fn, ms = 0) {
      const id = ++seq;
      timers.set(id, { at: now + ms, fn, every: 0 });
      return id;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
    setInterval(fn, ms) {
      const id = ++seq;
      timers.set(id, { at: now + ms, fn, every: ms });
      return id;
    },
    clearInterval(id) {
      timers.delete(id);
    },
    /** how many timers are pending */
    pending: () => timers.size,
    /** move the clock `ms` forward, firing each timer due on the way, in time order */
    tick(ms) {
      const end = now + ms;
      for (;;) {
        let next = null;
        for (const [id, t] of timers) if (t.at <= end && (next === null || t.at < next[1].at)) next = [id, t];
        if (next === null) break;
        const [id, t] = next;
        now = t.at;
        if (t.every > 0) t.at += t.every;
        else timers.delete(id);
        t.fn();
      }
      now = end;
    },
  };
  return clock;
}

export function memoryStorage(init = {}) {
  const m = new Map(Object.entries(init));
  return {
    getItem: (k) => (m.has(k) ? m.get(k) : null),
    setItem: (k, v) => void m.set(k, String(v)),
    removeItem: (k) => void m.delete(k),
    clear: () => m.clear(),
    get length() {
      return m.size;
    },
  };
}

/** Let every settled promise's callbacks run (a reply's `.then` lands). */
export const flush = () => new Promise((r) => setImmediate(r));
