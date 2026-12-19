import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE CHAT VIEW, LIVE (#994): the whole renderer mounted on a small DOM stand-in, its calls
// answered by the test, its timers fired by the test. A view mounted again on the same shadow
// root draws new rows, and the mount that went does nothing more; a chain of calls this view
// started keeps drawing the stored rows while its next call runs.

const JS = fileURLToPath(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js", import.meta.url));
const STATE = fileURLToPath(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_state.js", import.meta.url));
// the page gets the state module in front of the renderer, as one module (`chat_bundle.rs`)
const src = `${readFileSync(STATE, "utf8")}\n${readFileSync(JS, "utf8")}`.replace(/^export function mount/m, "function mount");

type Obj = Record<string, unknown>;

class Node_ {
  parentNode: El | null = null;
  remove(): void {
    const p = this.parentNode;
    if (p === null) return;
    p.children.splice(p.children.indexOf(this as unknown as El), 1);
    this.parentNode = null;
  }
}
class Text_ extends Node_ {
  data: string;
  constructor(data: string) {
    super();
    this.data = data;
  }
  get textContent(): string {
    return this.data;
  }
}
class El extends Node_ {
  children: (El | Text_)[] = [];
  tagName: string;
  id = "";
  className = "";
  hidden = false;
  disabled = false;
  title = "";
  type = "";
  value = "";
  placeholder = "";
  dataset: Record<string, string> = {};
  style: Record<string, string> = {};
  attrs: Record<string, string> = {};
  scrollTop = 0;
  scrollHeight = 0;
  clientHeight = 0;
  onclick: unknown = null;
  onkeydown: unknown = null;
  constructor(tag: string) {
    super();
    this.tagName = tag.toUpperCase();
  }
  get classList() {
    const cls = (): string[] => this.className.split(" ").filter((c) => c !== "");
    return {
      add: (c: string) => {
        if (!cls().includes(c)) this.className = [...cls(), c].join(" ");
      },
      remove: (c: string) => {
        this.className = cls().filter((x) => x !== c).join(" ");
      },
      contains: (c: string) => cls().includes(c),
    };
  }
  get textContent(): string {
    return this.children.map((c) => c.textContent).join("");
  }
  set textContent(t: string) {
    for (const c of [...this.children]) c.remove();
    if (t !== "") this.appendChild(new Text_(t));
  }
  set innerHTML(html: string) {
    for (const c of [...this.children]) c.remove();
    parseInto(this, html);
  }
  appendChild<T extends El | Text_>(c: T): T {
    c.remove();
    c.parentNode = this;
    this.children.push(c);
    return c;
  }
  append(...cs: (El | Text_ | string)[]): void {
    for (const c of cs) this.appendChild(typeof c === "string" ? new Text_(c) : c);
  }
  replaceChildren(...cs: El[]): void {
    for (const c of [...this.children]) c.remove();
    this.append(...cs);
  }
  contains(n: unknown): boolean {
    return n === this || this.children.some((c) => c instanceof El && c.contains(n));
  }
  setAttribute(k: string, v: string): void {
    this.attrs[k] = v;
  }
  private ears = new Map<string, Array<() => void>>();
  addEventListener(name: string, fn: () => void): void {
    this.ears.set(name, [...(this.ears.get(name) ?? []), fn]);
  }
  removeEventListener(): void {}
  fire(name: string): void {
    for (const fn of this.ears.get(name) ?? []) fn();
  }
  getElementById(id: string): El | null {
    return this.all().find((e) => e.id === id) ?? null;
  }
  querySelector(sel: string): El | null {
    return this.all().find((e) => e !== this && matches(e, sel)) ?? null;
  }
  querySelectorAll(sel: string): El[] {
    return this.all().filter((e) => e !== this && sel.split(",").some((one) => matches(e, one.trim())));
  }
  all(): El[] {
    return [this, ...this.children.flatMap((c) => (c instanceof El ? c.all() : []))];
  }
}
// ".cls", "tag", ".cls[data-x=\"v\"]"
function matches(e: El, sel: string): boolean {
  const m = /^([a-z]*)((?:\.[\w-]+)*)(?:\[data-([\w-]+)="([^"]*)"\])?$/.exec(sel);
  if (!m) throw new Error(`selector not supported here: ${sel}`);
  const [, tag, classes, key, val] = m;
  if (tag && e.tagName !== tag.toUpperCase()) return false;
  for (const c of (classes ?? "").split(".").filter((x) => x !== "")) if (!e.classList.contains(c)) return false;
  if (key !== undefined && e.dataset[key.replace(/-(\w)/g, (_, ch: string) => ch.toUpperCase())] !== val) return false;
  return true;
}
const VOID = new Set(["img", "input", "br"]);
function parseInto(root: El, html: string): void {
  const stack: El[] = [root];
  const re = /<(\/?)([a-z0-9]+)([^>]*)>|([^<]+)/g;
  for (let m = re.exec(html); m !== null; m = re.exec(html)) {
    const top = stack[stack.length - 1]!;
    if (m[4] !== undefined) {
      if (m[4].trim() !== "") top.appendChild(new Text_(m[4]));
      continue;
    }
    if (m[1] === "/") {
      stack.pop();
      continue;
    }
    const e = new El(m[2]!);
    for (const a of (m[3] ?? "").matchAll(/([\w-]+)(?:="([^"]*)")?/g)) {
      const [, k, v = ""] = a;
      if (k === "id") e.id = v;
      else if (k === "class") e.className = v;
      else if (k === "hidden") e.hidden = true;
      else if (k!.startsWith("data-")) e.dataset[k!.slice(5)] = v;
      else e.attrs[k!] = v;
    }
    top.appendChild(e);
    if (!VOID.has(m[2]!)) stack.push(e);
  }
}

// TIMERS the test fires itself
interface Timer {
  fn: () => void;
  ms: number;
  every: boolean;
}
function timers() {
  const live = new Map<number, Timer>();
  let n = 0;
  const add = (fn: () => void, ms: number, every: boolean): number => {
    live.set(++n, { fn, ms, every });
    return n;
  };
  const clear = (id: number): void => {
    live.delete(id);
  };
  return {
    api: {
      setTimeout: (fn: () => void, ms: number) => add(fn, ms, false),
      setInterval: (fn: () => void, ms: number) => add(fn, ms, true),
      clearTimeout: clear,
      clearInterval: clear,
    },
    /** fire every one-shot timer that is set now */
    fire(): number {
      const due = [...live].filter(([, t]) => !t.every);
      for (const [id, t] of due) {
        live.delete(id);
        t.fn();
      }
      return due.length;
    },
    get intervals(): number {
      return [...live.values()].filter((t) => t.every).length;
    },
  };
}

// the answers come back as promises: their continuations are microtasks, drained here
const drain = async (): Promise<void> => {
  for (let i = 0; i < 200; i++) await Promise.resolve();
};

function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

type Answer = (p: Obj) => unknown;

/** The page: one shadow root per frame, the agent's event listeners, the renderer module. */
function page() {
  const t = timers();
  const ctx = vm.createContext({
    document: { createElement: (tag: string) => new El(tag), createTextNode: (s: string) => new Text_(s) },
    window: { addEventListener() {}, removeEventListener() {} },
    MutationObserver: class {
      observe(): void {}
      disconnect(): void {}
    },
    CSS: { escape: (s: string) => s },
    Date,
    Math,
    JSON,
    Map,
    Number,
    Object,
    Array,
    String,
    Promise,
    ...t.api,
  });
  vm.runInContext(`${src}\nthis.mount = mount;`, ctx);
  const mountFn = (ctx as unknown as { mount(c: unknown): () => void }).mount;
  const listeners = new Set<(p: Obj) => void>();
  const root = new El("#shadow-root");
  // the page's own: what `ctx.page.keep` holds for the agent, and the reconnect hook
  const kept = new Map<string, unknown>();
  const back = new Set<() => void>();
  const calls: Obj[] = [];
  /** mount the renderer on the shared root, as the page's `draw` does: a fresh body each time */
  const mount = (answer: Answer, reflect: () => unknown = () => ({ id: "lead", display_name: "Lead", provider_id: "p" })) => {
    root.replaceChildren();
    const body = new El("div");
    body.className = "view";
    root.appendChild(body);
    const mine = new Set<(p: Obj) => void>();
    const mine_off = new Set<() => void>();
    const unmount = mountFn({
      id: "lead",
      root,
      body,
      page: {
        skin: "",
        answer: async () => ({}),
        mount: () => () => {},
        keep: (make: () => unknown) => {
          if (!kept.has("lead")) kept.set("lead", make());
          return kept.get("lead");
        },
        onReconnect: (fn: () => void) => {
          back.add(fn);
          mine_off.add(() => back.delete(fn));
          return () => back.delete(fn);
        },
      },
      agent: {
        call: (p: Obj) => {
          calls.push(p);
          return Promise.resolve(answer(p));
        },
        reflect: () => Promise.resolve(reflect()),
        on: (fn: (p: Obj) => void) => {
          listeners.add(fn);
          mine.add(fn);
          return () => {
            listeners.delete(fn);
            mine.delete(fn);
          };
        },
      },
    });
    return {
      body,
      /** the page's unmount: the renderer's, then every listener it took, then an empty root */
      unmount: () => {
        unmount();
        for (const fn of mine) listeners.delete(fn);
        for (const off of mine_off) off();
        root.replaceChildren();
      },
    };
  };
  const emit = (p: Obj): void => {
    for (const fn of [...listeners]) fn(p);
  };
  const reconnect = (): void => {
    for (const fn of [...back]) fn();
  };
  return { t, root, mount, emit, calls, listeners, reconnect, back, kept };
}

/** the agent's stored rows, read through `history` (one page) and `rows` */
function store() {
  const rows: Obj[] = [];
  const answer: Answer = (p) => {
    if (p["type"] === "history") {
      const after = typeof p["after"] === "number" ? (p["after"] as number) : 0;
      return { rows: rows.filter((r) => (r["id"] as number) > after) };
    }
    if (p["type"] === "rows") return { rows: [], next: null };
    if (p["type"] === "status") return { current: null };
    if (p["type"] === "inquiries") return { inquiries: [] };
    return {};
  };
  const add = (role: string, head: string, source?: string): void => {
    rows.push({ id: rows.length + 1, role, head, kind: "msg", ...(source === undefined ? {} : { attributes: { source } }) });
  };
  return { rows, answer, add };
}

const dialogText = (root: El): string => root.getElementById("dialog")!.textContent;
const bubbles = (root: El): string[] => root.getElementById("dialog")!.querySelectorAll(".msg").map((m) => m.textContent);

test("a view mounted again on the same root draws new rows; the mount that went does nothing more", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  st.add("assistant", "hi there");
  // the first mount's `inquiries` and `status` replies are held until after it is gone
  const heldInq = deferred<unknown>();
  const heldStatus = deferred<unknown>();
  const first = pg.mount((p) => (p["type"] === "inquiries" ? heldInq.promise : p["type"] === "status" ? heldStatus.promise : st.answer(p)));
  await drain();
  assert.deepEqual(bubbles(pg.root), ["hello", "hi there"], "the first mount drew the stored rows");
  first.unmount();
  assert.equal(pg.listeners.size, 0, "the first mount's listener went with it");
  assert.equal(pg.t.intervals, 0, "its clock went with it");

  const second = pg.mount(st.answer);
  await drain();
  assert.deepEqual(bubbles(pg.root), ["hello", "hi there"]);
  const badge = pg.root.getElementById("badge")!;
  assert.equal(badge.hidden, true, "the second mount is idle");

  // the first mount's replies land now: an open question and a running call. Its lookups by
  // id would find the second mount's markup (one shadow root): it must touch nothing.
  const before = pg.calls.length;
  heldStatus.resolve({ current: { phase: "thinking", is_mine: false } });
  heldInq.resolve({ inquiries: [{ re: 9, text: "which one?", kind: "text", ts: 1 }] });
  await drain();
  assert.equal(badge.dataset["state"], "idle", "the gone mount drew no state on the new badge");
  assert.equal(badge.hidden, true);
  assert.equal(pg.root.getElementById("stop")!.hidden, true, "the gone mount showed no Stop on the new view");
  assert.equal(pg.root.getElementById("dialog")!.querySelector(".inq"), null, "the gone mount drew no question card");
  assert.equal(pg.calls.length, before, "the gone mount asked nothing more");

  // another client's call stores a new row: the second mount draws it
  st.add("user", "[from planner · msg 4] the plan is ready", "planner");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "s9" } });
  pg.t.fire();
  await drain();
  assert.ok(bubbles(pg.root).includes("the plan is ready"), `the new row is drawn: ${JSON.stringify(bubbles(pg.root))}`);
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "done", detail: { send_id: "s9", reason: "ok" } });
  st.add("assistant", "on it");
  pg.t.fire();
  await drain();
  pg.t.fire();
  await drain();
  assert.ok(bubbles(pg.root).includes("on it"), `the answer row is drawn: ${JSON.stringify(bubbles(pg.root))}`);
  second.unmount();
});

test("a mount that goes while its reflect is out never writes into the next mount", async () => {
  const pg = page();
  const st = store();
  const held = deferred<unknown>();
  const first = pg.mount(st.answer, () => held.promise);
  first.unmount();
  pg.mount(st.answer, () => ({ id: "lead", display_name: "Lead", provider_id: "p" }));
  await drain();
  const before = pg.calls.length;
  held.resolve({ id: "lead", display_name: "OLD NAME" });
  await drain();
  assert.equal(pg.root.getElementById("name")!.textContent, "Lead", "the gone mount did not name the new view");
  assert.ok(!dialogText(pg.root).includes("No model set"), "the gone mount said nothing");
  assert.equal(pg.calls.length, before, "the gone mount read nothing");
});

test("an event handed to a listener that went during it is not drawn", async () => {
  const pg = page();
  const st = store();
  const first = pg.mount(st.answer);
  await drain();
  // the socket hands an event to the listeners it held when the event came
  const held = [...pg.listeners];
  first.unmount();
  const second = pg.mount(st.answer);
  await drain();
  const before = pg.calls.length;
  for (const fn of held) fn({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "x" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(pg.root.getElementById("stop")!.hidden, true, "the gone mount showed no Stop on the new view");
  assert.equal(pg.calls.length, before, "the gone mount read nothing");
  second.unmount();
});

test("a chain of calls this view started keeps drawing the stored rows while its next call runs", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const status = pg.calls.find((c) => c["type"] === "status");
  const me = String(status?.["client_id"]);
  assert.match(me, /^web_/);
  const ev = (p: Obj): void => pg.emit({ source: "lead", client_id: me, ...p });

  // the person's message starts the chain; every call of it carries this view's client id
  st.add("user", "plan the release");
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  ev({ type: "part_start", kind: "thinking", stream_id: "a1" });
  ev({ type: "part_delta", stream_id: "a1", text: "who first" });
  ev({ type: "part_end", stream_id: "a1" });
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok" } });
  // the call's row (a send to the planner) and its reply are stored; the reply wakes the
  // next call AT ONCE, before this view reads the rows
  st.add("assistant", '{"name":"send","arguments":{"routing":{"target_id":"planner"},"payload":{"type":"send","text":"plan"}}}');
  st.add("user", "[reply to 2 · send] ok", "lead");
  st.add("user", "[from planner · msg 4] the plan is ready", "planner");
  ev({ type: "status", phase: "thinking", detail: { send_id: "b" } });
  ev({ type: "part_start", kind: "thinking", stream_id: "b1" });
  ev({ type: "part_delta", stream_id: "b1", text: "now the tests" });

  // the read the first call's end asked for lands while the next call thinks
  while (pg.t.fire() > 0) await drain();
  assert.ok(bubbles(pg.root).includes("the plan is ready"), `the planner's message is drawn while the next call runs: ${JSON.stringify(bubbles(pg.root))}`);
  assert.ok(dialogText(pg.root).includes("1 tool call"), "the stored send is drawn as its tool group");
  const dialog = pg.root.getElementById("dialog")!;
  const liveThought = dialog.querySelectorAll("details.think.live");
  assert.equal(liveThought.length, 1, "the running call's live thought is kept");
  assert.equal(liveThought[0]!.textContent.includes("now the tests"), true);
  assert.equal(dialog.children[dialog.children.length - 2], liveThought[0], "it stays after the rows drawn, before the status row");
  assert.equal(dialog.children[dialog.children.length - 1]!.dataset["part"], "live-status", "the status row is the last");

  // more of the running call still reaches the kept node
  ev({ type: "part_delta", stream_id: "b1", text: ", then docs" });
  assert.ok(liveThought[0]!.textContent.includes("now the tests, then docs"));

  // the chain goes on: the call's words stream live, then come from its stored row, once,
  // while a third call runs
  ev({ type: "part_end", stream_id: "b1" });
  ev({ type: "part_start", kind: "text", stream_id: "b2" });
  ev({ type: "part_delta", stream_id: "b2", text: "release planned" });
  ev({ type: "part_end", stream_id: "b2" });
  ev({ type: "status", phase: "done", detail: { send_id: "b", reason: "ok" } });
  st.add("assistant", "release planned");
  st.add("user", "[from tester · msg 7] tests pass", "tester");
  ev({ type: "status", phase: "thinking", detail: { send_id: "c" } });
  while (pg.t.fire() > 0) await drain();
  const shown = bubbles(pg.root);
  assert.equal(shown.filter((t) => t === "release planned").length, 1, `the answer is drawn once, from its row: ${JSON.stringify(shown)}`);
  assert.ok(shown.includes("tests pass"), `the tester's message is drawn while a third call runs: ${JSON.stringify(shown)}`);
  v.unmount();
});

test("a queued send settles by its stored row, and a redraw never waits for it (#1245)", async () => {
  const pg = page();
  const st = store();
  let ack: (v: unknown) => void = () => {};
  const v = pg.mount((p) => (p["type"] === "send" ? new Promise((r) => (ack = r)) : st.answer(p)));
  await drain();
  pg.root.getElementById("text")!.value = "queued words";
  (pg.root.getElementById("send")!.onclick as () => void)();
  assert.equal(pg.root.getElementById("queue")!.textContent, "queued words", "the bubble is queued");
  // the message is stored; another client's pass starts: the redraw is not held back
  st.add("user", "queued words");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "z" } });
  while (pg.t.fire() > 0) await drain();
  assert.deepEqual(bubbles(pg.root), ["queued words"], "the stored row is drawn from the history, the bubble left the queue");
  assert.equal(pg.root.getElementById("queue")!.textContent, "", "no bubble waits in the queue");
  ack({ accepted: true, re: 1 });
  await drain();
  assert.deepEqual(bubbles(pg.root), ["queued words"], "the ack of a settled send changes nothing");
  v.unmount();
});

test("two queued sends settle although one pass event names one send id; the history redraws (#1245)", async () => {
  const pg = page();
  const st = store();
  let n = 0;
  const v = pg.mount((p) => (p["type"] === "send" ? { accepted: true, re: ++n } : st.answer(p)));
  await drain();
  const send = (t: string): void => {
    pg.root.getElementById("text")!.value = t;
    (pg.root.getElementById("send")!.onclick as () => void)();
  };
  send("M2");
  send("M3");
  await drain();
  assert.equal(pg.root.getElementById("queue")!.querySelectorAll(".queued").length, 2, "both wait, acked with their row ids");
  st.add("user", "M2");
  st.add("user", "M3");
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  // one `thinking` with the first message's send id, then done
  pg.emit({ type: "status", source: "lead", client_id: me, phase: "thinking", detail: { send_id: "m2" } });
  st.add("assistant", "answered both");
  pg.emit({ type: "status", source: "lead", client_id: me, phase: "done", detail: { send_id: "m2", reason: "ok" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(pg.root.getElementById("queue")!.querySelectorAll(".queued").length, 0, "both settled");
  assert.deepEqual(bubbles(pg.root), ["M2", "M3", "answered both"], "the history redraws with the reply");
  v.unmount();
});

test("the send-now button shows while a reply is generated and sends with force", async () => {
  const pg = page();
  const st = store();
  const sent: Obj[] = [];
  const v = pg.mount((p) => {
    if (p["type"] === "send") {
      sent.push(p);
      return new Promise(() => {});
    }
    return st.answer(p);
  });
  await drain();
  const now = pg.root.getElementById("sendnow")!;
  assert.equal(now.hidden, true, "hidden while nothing is generated");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "streaming", detail: { send_id: "n1" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(now.hidden, false, "offered while a reply is generated");
  pg.root.getElementById("text")!.value = "right now";
  (now.onclick as () => void)();
  assert.equal(sent.length, 1);
  assert.equal(sent[0]!["force"], true);
  assert.equal(sent[0]!["text"], "right now");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "done", detail: { send_id: "n1", reason: "ok" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(now.hidden, true, "gone once the reply ended");
  v.unmount();
});

test("the view registers for the page's reconnect and drops it at unmount; a reconnect reads the rows again (#1244)", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  assert.equal(pg.back.size, 1, "the view registered for the reconnect hook");
  // rows stored while the socket was down: no event reached the view
  st.add("user", "hello");
  st.add("assistant", '{"name":"send","arguments":{"routing":{"target_id":"files"},"payload":{"type":"read"}}}');
  st.add("user", "[reply to 2 · read] contents", "lead");
  st.add("assistant", "all done");
  assert.deepEqual(bubbles(pg.root), [], "nothing drawn without an event");
  const before = pg.calls.length;
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  const asked = pg.calls.slice(before).map((c) => c["type"]);
  for (const want of ["status", "inquiries", "history"]) assert.ok(asked.includes(want), `re-read ${want}: ${asked.join(",")}`);
  assert.deepEqual(bubbles(pg.root), ["hello", "all done"], "the stored rows are drawn with no new event");
  assert.ok(dialogText(pg.root).includes("1 tool call"));
  v.unmount();
  assert.equal(pg.back.size, 0, "the hook is dropped at unmount");
});

test("a reconnect while the view thinks its call runs reads the agent's state: a lost end event does not stick (#1244)", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  pg.emit({ type: "status", source: "lead", client_id: me, phase: "thinking", detail: { send_id: "a" } });
  assert.equal(pg.root.getElementById("stop")!.hidden, false);
  // the end event is lost; the agent is idle now
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(pg.root.getElementById("stop")!.hidden, true, "no Stop for a call that ended");
  assert.equal(pg.root.getElementById("badge")!.dataset["state"], "idle");
  v.unmount();
});

test("queued sends and the draft survive switching away and back (#1249)", async () => {
  const pg = page();
  const st = store();
  const first = pg.mount((p) => (p["type"] === "send" ? { accepted: true, re: 1 } : st.answer(p)));
  await drain();
  const text = pg.root.getElementById("text")!;
  text.value = "M2";
  (pg.root.getElementById("send")!.onclick as () => void)();
  await drain();
  text.value = "half a thought";
  first.unmount();
  assert.equal(pg.kept.size, 1, "the page kept the model");
  // another agent's view comes and goes; this agent's view mounts again
  const second = pg.mount(st.answer);
  await drain();
  assert.equal(pg.root.getElementById("queue")!.querySelectorAll(".queued").length, 1, "the queued bubble is shown again");
  assert.equal(pg.root.getElementById("queue")!.textContent, "M2");
  // then its row is stored and read: it settles although the view that sent it was not mounted
  st.add("user", "M2");
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(pg.root.getElementById("queue")!.querySelectorAll(".queued").length, 0, "it settled by its stored row");
  assert.deepEqual(bubbles(pg.root), ["M2"]);
  second.unmount();
});

test("the draft is kept by the model while typing and drawn again by the next view (#1249)", async () => {
  const pg = page();
  const st = store();
  const first = pg.mount(st.answer);
  await drain();
  const model = pg.kept.get("lead") as { draft: string };
  model.draft = "unsent words";
  first.unmount();
  pg.mount(st.answer);
  await drain();
  assert.equal(pg.root.getElementById("text")!.value, "unsent words");
});

test("the send button sends while the composer holds text, and stops only when it is empty (#1245)", async () => {
  const pg = page();
  const st = store();
  const sent: Obj[] = [];
  const v = pg.mount((p) => {
    if (p["type"] === "send" || p["type"] === "stop") {
      sent.push(p);
      return { accepted: true, re: 9 };
    }
    return st.answer(p);
  });
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  pg.emit({ type: "status", source: "lead", client_id: me, phase: "thinking", detail: { send_id: "a" } });
  const text = pg.root.getElementById("text")!;
  const send = pg.root.getElementById("send")!;
  text.value = "next one";
  (send.onclick as () => void)();
  assert.deepEqual(sent.map((c) => c["type"]), ["send"], "the text is sent, not dropped by a Stop");
  (send.onclick as () => void)();
  assert.deepEqual(sent.map((c) => c["type"]), ["send", "stop"], "with an empty composer the same button stops");
  v.unmount();
});

test("the live status row: thinking, calling a target's verb, asks you; never stored; last in the conversation (#1250)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hi");
  const v = pg.mount(st.answer);
  await drain();
  const row = (): { text: string; hidden: boolean; last: boolean } => {
    const d = pg.root.getElementById("dialog")!;
    const e = d.querySelector('[data-part="live-status"]')!;
    return { text: e.textContent, hidden: e.hidden, last: d.children[d.children.length - 1] === e };
  };
  assert.equal(row().hidden, true, "idle: no row");
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p: Obj): void => pg.emit({ source: "lead", client_id: me, ...p });
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  assert.deepEqual([row().text, row().hidden, row().last], ["thinking…", false, true]);
  ev({ type: "status", phase: "tool_calling", detail: { send_id: "a", tool: { call_id: "c1", target: "files", verb: "read", args: {} } } });
  assert.equal(row().text, "calling files read…");
  ev({ type: "status", phase: "tool_calling", detail: { send_id: "a", tool: { call_id: "c1", target: "files", verb: "read", args: {}, reply_preview: "ok" } } });
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  assert.equal(row().text, "thinking…", "the call is over");
  // a stored reply row arrives, the pass ends: the row is gone
  ev({ type: "part_start", kind: "text", stream_id: "t1" });
  ev({ type: "part_delta", stream_id: "t1", text: "the answer" });
  assert.equal(row().last, true, "a live part joins before the status row");
  ev({ type: "part_end", stream_id: "t1" });
  st.add("assistant", "the answer");
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(row().hidden, true, "gone after the reply");
  assert.ok(bubbles(pg.root).includes("the answer"));
  assert.equal(row().last, true, "the status row stays last after the history redraw");
  v.unmount();
});

test("the live status row says 'asks you' while a question is open, and 'waiting on job N' while a started job runs (#1250)", async () => {
  const pg = page();
  const st = store();
  let open = true;
  const v = pg.mount((p) => (p["type"] === "inquiries" ? { inquiries: open ? [{ re: 3, text: "which?", kind: "text", ts: 1 }] : [] } : st.answer(p)));
  await drain();
  const e = (): { text: string; hidden: boolean } => {
    const n = pg.root.getElementById("dialog")!.querySelector('[data-part="live-status"]')!;
    return { text: n.textContent, hidden: n.hidden };
  };
  assert.equal(e().text, "asks you");
  open = false;
  pg.emit({ type: "inquiry_closed", asker: "lead" });
  await drain();
  assert.equal(e().hidden, true);
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p: Obj): void => pg.emit({ source: "lead", client_id: me, ...p });
  ev({ type: "status", phase: "tool_calling", detail: { send_id: "a", tool: { call_id: "j", target: "shell", verb: "run", args: {}, reply_preview: '{"job_id":12,"status":"running"}' } } });
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok" } });
  await drain();
  assert.equal(e().text, "waiting on job 12");
  // its end message is stored and read: the wait is over
  st.add("user", '[exec job 12 ended] {"job_id":12,"status":"done","exit_code":0}');
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(e().hidden, true);
  v.unmount();
});

test("follow only at the last message: scrolled up the view stays and a down control shows; a click returns (#1242)", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const dialog = pg.root.getElementById("dialog")!;
  const down = pg.root.getElementById("down")!;
  const model = pg.kept.get("lead") as { following: boolean };
  assert.equal(down.hidden, true, "at the end: no control");
  assert.equal(model.following, true);
  // the reader scrolls up
  dialog.scrollHeight = 2000;
  dialog.clientHeight = 400;
  dialog.scrollTop = 100;
  (dialog as unknown as { fire: (n: string) => void }).fire("scroll");
  assert.equal(model.following, false);
  assert.equal(down.hidden, false, "the control shows");
  (down.onclick as () => void)();
  assert.equal(model.following, true);
  assert.equal(dialog.scrollTop, 2000, "jumped to the end");
  assert.equal(down.hidden, true);
  v.unmount();
});

test("the head shows the running total of the newest priced row, and an assistant bubble its pass cost (#970)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  st.rows.push({ id: 2, role: "assistant", head: "hi there", kind: "msg", attributes: { cost: { usd: 0.0123, running: { usd: 0.0123 } } } });
  const m = pg.mount(st.answer);
  await drain();
  const cost = pg.root.getElementById("cost")!;
  assert.equal(cost.hidden, false, "a priced chat shows its total");
  assert.equal(cost.textContent, "$0.012");
  assert.ok(dialogText(pg.root).includes("$0.012"), "the bubble carries its pass cost");
  // a later priced row moves the total
  st.rows.push({ id: 3, role: "assistant", head: "more", kind: "msg", attributes: { cost: { usd: 0.5, running: { usd: 0.5123 } } } });
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "s9" } });
  pg.t.fire();
  await drain();
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "done", detail: { send_id: "s9", reason: "ok" } });
  pg.t.fire();
  await drain();
  pg.t.fire();
  await drain();
  assert.equal(cost.textContent, "$0.512");
  m.unmount();
});
