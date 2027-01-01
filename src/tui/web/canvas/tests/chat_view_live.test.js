import { test } from "node:test";
import assert from "node:assert/strict";
import * as chatState from "../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_state.js";
import { arrivals, attach, failedReply } from "../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js";
import { signal } from "../src/client/vm.js";

// THE CHAT VIEW, LIVE (#994): the whole renderer mounted on a small DOM stand-in, its calls
// answered by the test, its timers fired by the test. A view mounted again on the same shadow
// root draws new rows, and the mount that went does nothing more; a chain of calls this view
// started keeps drawing the stored rows while its next call runs.

// the page gets the state module in front of the renderer (`chat_bundle.rs`), whose `mount` hands
// its steps to the view-model; here the test hands chat_state.js's exports to `attach`.

class Node_ {
  parentNode = null;
  remove() {
    const p = this.parentNode;
    if (p === null) return;
    p.children.splice(p.children.indexOf(this), 1);
    this.parentNode = null;
  }
}
class Text_ extends Node_ {
  data;
  constructor(data) {
    super();
    this.data = data;
  }
  get textContent() {
    return this.data;
  }
}
class El extends Node_ {
  children = [];
  tagName;
  id = "";
  className = "";
  hidden = false;
  disabled = false;
  title = "";
  type = "";
  value = "";
  placeholder = "";
  dataset = {};
  style = { setProperty(k, v) { this[k] = v; } };
  attrs = {};
  scrollTop = 0;
  scrollHeight = 0;
  clientHeight = 0;
  onclick = null;
  onkeydown = null;
  constructor(tag) {
    super();
    this.tagName = tag.toUpperCase();
  }
  get classList() {
    const cls = () => this.className.split(" ").filter((c) => c !== "");
    return {
      add: (c) => {
        if (!cls().includes(c)) this.className = [...cls(), c].join(" ");
      },
      remove: (c) => {
        this.className = cls().filter((x) => x !== c).join(" ");
      },
      contains: (c) => cls().includes(c),
    };
  }
  get textContent() {
    return this.children.map((c) => c.textContent).join("");
  }
  set textContent(t) {
    for (const c of [...this.children]) c.remove();
    if (t !== "") this.appendChild(new Text_(t));
  }
  set innerHTML(html) {
    for (const c of [...this.children]) c.remove();
    parseInto(this, html);
  }
  appendChild(c) {
    c.remove();
    c.parentNode = this;
    this.children.push(c);
    return c;
  }
  insertBefore(c, ref) {
    if (ref === null) return this.appendChild(c);
    c.remove();
    c.parentNode = this;
    this.children.splice(this.children.indexOf(ref), 0, c);
    return c;
  }
  append(...cs) {
    for (const c of cs) this.appendChild(typeof c === "string" ? new Text_(c) : c);
  }
  replaceChildren(...cs) {
    for (const c of [...this.children]) c.remove();
    this.append(...cs);
  }
  contains(n) {
    return n === this || this.children.some((c) => c instanceof El && c.contains(n));
  }
  setAttribute(k, v) {
    this.attrs[k] = v;
  }
  ears = new Map();
  addEventListener(name, fn) {
    this.ears.set(name, [...(this.ears.get(name) ?? []), fn]);
  }
  removeEventListener() {}
  fire(name) {
    for (const fn of this.ears.get(name) ?? []) fn();
  }
  getElementById(id) {
    return this.all().find((e) => e.id === id) ?? null;
  }
  querySelector(sel) {
    return this.all().find((e) => e !== this && matches(e, sel)) ?? null;
  }
  querySelectorAll(sel) {
    return this.all().filter((e) => e !== this && sel.split(",").some((one) => matches(e, one.trim())));
  }
  all() {
    return [this, ...this.children.flatMap((c) => (c instanceof El ? c.all() : []))];
  }
}
// ".cls", "tag", ".cls[data-x=\"v\"]"
function matches(e, sel) {
  const m = /^([a-z]*)((?:\.[\w-]+)*)(?:\[data-([\w-]+)="([^"]*)"\])?$/.exec(sel);
  if (!m) throw new Error(`selector not supported here: ${sel}`);
  const [, tag, classes, key, val] = m;
  if (tag && e.tagName !== tag.toUpperCase()) return false;
  for (const c of (classes ?? "").split(".").filter((x) => x !== "")) if (!e.classList.contains(c)) return false;
  if (key !== undefined && e.dataset[key.replace(/-(\w)/g, (_, ch) => ch.toUpperCase())] !== val) return false;
  return true;
}
const VOID = new Set(["img", "input", "br"]);
function parseInto(root, html) {
  const stack = [root];
  const re = /<(\/?)([a-z0-9]+)([^>]*)>|([^<]+)/g;
  for (let m = re.exec(html); m !== null; m = re.exec(html)) {
    const top = stack[stack.length - 1];
    if (m[4] !== undefined) {
      if (m[4].trim() !== "") top.appendChild(new Text_(m[4]));
      continue;
    }
    if (m[1] === "/") {
      stack.pop();
      continue;
    }
    const e = new El(m[2]);
    for (const a of (m[3] ?? "").matchAll(/([\w-]+)(?:="([^"]*)")?/g)) {
      const [, k, v = ""] = a;
      if (k === "id") e.id = v;
      else if (k === "class") e.className = v;
      else if (k === "hidden") e.hidden = true;
      else if (k.startsWith("data-")) e.dataset[k.slice(5)] = v;
      else e.attrs[k] = v;
    }
    top.appendChild(e);
    if (!VOID.has(m[2])) stack.push(e);
  }
}

function timers() {
  const live = new Map();
  let n = 0;
  const add = (fn, ms, every) => {
    live.set(++n, { fn, ms, every });
    return n;
  };
  const clear = (id) => {
    live.delete(id);
  };
  return {
    api: {
      setTimeout: (fn, ms) => add(fn, ms, false),
      setInterval: (fn, ms) => add(fn, ms, true),
      clearTimeout: clear,
      clearInterval: clear,
    },
    /** fire every one-shot timer that is set now */
    fire() {
      const due = [...live].filter(([, t]) => !t.every);
      for (const [id, t] of due) {
        live.delete(id);
        t.fn();
      }
      return due.length;
    },
    get intervals() {
      return [...live.values()].filter((t) => t.every).length;
    },
  };
}

// the answers come back as promises: their continuations are microtasks, drained here
const drain = async () => {
  for (let i = 0; i < 200; i++) await Promise.resolve();
};

function deferred() {
  let resolve;
  const promise = new Promise((r) => (resolve = r));
  return { promise, resolve };
}

/** The page: one shadow root per frame, the agent's event listeners, the renderer module. */
function page() {
  const t = timers();
  // the page's globals the view reads (no DOM in node)
  globalThis.document = { querySelector: () => null, createElement: (tag) => new El(tag), createTextNode: (s) => new Text_(s) };
  globalThis.window = { addEventListener() {}, removeEventListener() {} };
  // the view's observers of its dialog: `mutate` runs them, as the browser does after a change
  const watchers = new Set();
  globalThis.MutationObserver = class {
    constructor(fn) {
      this.fn = fn;
    }
    observe() {
      watchers.add(this);
    }
    disconnect() {
      watchers.delete(this);
    }
  };
  const mutate = () => {
    for (const w of [...watchers]) w.fn([]);
  };
  // the view's observers of its dialog's box: `resize` runs them, as the browser does after a layout
  const sized = new Set();
  globalThis.ResizeObserver = class {
    constructor(fn) {
      this.fn = fn;
    }
    observe() {
      sized.add(this);
    }
    disconnect() {
      sized.delete(this);
    }
  };
  const resize = () => {
    for (const w of [...sized]) w.fn([]);
  };
  // the view's watches of what is in view: `inView(on)` tells each what the browser would
  const viewed = new Set();
  globalThis.IntersectionObserver = class {
    constructor(fn) {
      this.fn = fn;
    }
    observe(el) {
      this.el = el;
      viewed.add(this);
    }
    disconnect() {
      viewed.delete(this);
    }
  };
  const inView = (on) => {
    for (const w of [...viewed]) w.fn([{ isIntersecting: on, target: w.el }]);
  };
  const clock = { ...t.api, now: () => Date.now() };
  const listeners = new Set();
  const root = new El("#shadow-root");
  // the page's own: what `ctx.page.keep` holds for the agent, and the reconnect hook
  const kept = new Map();
  const back = new Set();
  const calls = [];
  /** mount the renderer on the shared root, as the page's `draw` does: a fresh body each time */
  const mount = (answer, reflect = () => ({ id: "lead", display_name: "Lead", provider_id: "p" }), services = {}) => {
    root.replaceChildren();
    const body = new El("div");
    body.className = "view";
    root.appendChild(body);
    const mine = new Set();
    const mine_off = new Set();
    const unmount = attach({
      id: "lead",
      root,
      body,
      page: {
        ...services,
        skin: "",
        mount: services.mount ?? (() => () => {}),
        keep: (make) => {
          if (!kept.has("lead")) kept.set("lead", make());
          return kept.get("lead");
        },
        onReconnect: (fn) => {
          back.add(fn);
          mine_off.add(() => back.delete(fn));
          return () => back.delete(fn);
        },
      },
      agent: {
        call: (p) => {
          calls.push(p);
          return Promise.resolve(answer(p));
        },
        reflect: () => Promise.resolve(reflect()),
        on: (fn) => {
          listeners.add(fn);
          mine.add(fn);
          return () => {
            listeners.delete(fn);
            mine.delete(fn);
          };
        },
      },
    }, { state: chatState, clock });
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
  const emit = (p) => {
    for (const fn of [...listeners]) fn(p);
  };
  const reconnect = () => {
    for (const fn of [...back]) fn();
  };
  return { t, root, mount, emit, calls, listeners, reconnect, back, kept, mutate, resize, inView, viewed };
}

/** the agent's stored rows, read through `history` (one page) and `rows` */
function store() {
  const rows = [];
  const answer = (p) => {
    if (p["type"] === "history") {
      const after = typeof p["after"] === "number" ? (p["after"]) : 0;
      return { rows: rows.filter((r) => (r["id"]) > after), total: rows.length };
    }
    if (p["type"] === "rows") return { rows: [], next: null };
    if (p["type"] === "status") return { current: null };
    if (p["type"] === "inquiries") return { inquiries: [] };
    return {};
  };
  const add = (role, head, source) => {
    // (a digest's `kind` is the row's role where it has none)
    rows.push({ id: rows.length + 1, role, head, kind: role, ...(source === undefined ? {} : { attributes: { source } }) });
  };
  return { rows, answer, add };
}

/** Opens a closed box, as the browser does. */
const openBox = (d) => {
  d.open = true;
  d.fire("toggle");
};
const dialogText = (root) => root.getElementById("dialog").textContent;
const bubbles = (root) => root.getElementById("dialog").querySelectorAll(".msg").map((m) => m.textContent);

test("a view mounted again on the same root draws new rows; the mount that went does nothing more", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  st.add("assistant", "hi there");
  // the first mount's `inquiries` and `status` replies are held until after it is gone
  const heldInq = deferred();
  const heldStatus = deferred();
  const first = pg.mount((p) => (p["type"] === "inquiries" ? heldInq.promise : p["type"] === "status" ? heldStatus.promise : st.answer(p)));
  await drain();
  assert.deepEqual(bubbles(pg.root), ["hello", "hi there"], "the first mount drew the stored rows");
  first.unmount();
  assert.equal(pg.listeners.size, 0, "the first mount's listener went with it");
  assert.equal(pg.t.intervals, 0, "its clock went with it");

  const second = pg.mount(st.answer);
  await drain();
  assert.deepEqual(bubbles(pg.root), ["hello", "hi there"]);
  const badge = pg.root.getElementById("badge");
  assert.equal(badge.hidden, true, "the second mount is idle");

  // the first mount's replies land now: an open question and a running call. Its lookups by
  // id would find the second mount's markup (one shadow root): it must touch nothing.
  const before = pg.calls.length;
  heldStatus.resolve({ current: { phase: "thinking", is_mine: false } });
  heldInq.resolve({ inquiries: [{ re: 9, text: "which one?", kind: "text", ts: 1 }] });
  await drain();
  assert.equal(badge.dataset["state"], "idle", "the gone mount drew no state on the new badge");
  assert.equal(badge.hidden, true);
  assert.equal(pg.root.getElementById("stop").hidden, true, "the gone mount showed no Stop on the new view");
  assert.equal(pg.root.getElementById("dialog").querySelector(".inq"), null, "the gone mount drew no question card");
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
  const held = deferred();
  const first = pg.mount(st.answer, () => held.promise);
  first.unmount();
  pg.mount(st.answer, () => ({ id: "lead", display_name: "Lead", provider_id: "p" }));
  await drain();
  const before = pg.calls.length;
  held.resolve({ id: "lead", display_name: "OLD NAME" });
  await drain();
  assert.equal(pg.root.getElementById("name").textContent, "Lead", "the gone mount did not name the new view");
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
  assert.equal(pg.root.getElementById("stop").hidden, true, "the gone mount showed no Stop on the new view");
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
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });

  // the person's message starts the chain; every call of it carries this view's client id
  st.add("user", "plan the release");
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  ev({ type: "part_start", kind: "thinking", stream_id: "a1" });
  ev({ type: "part_delta", stream_id: "a1", text: "who first" });
  ev({ type: "part_end", stream_id: "a1" });
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok" } });
  // the call's row (a send to the planner) and its reply are stored; the reply wakes the
  // next call AT ONCE, before this view reads the rows
  st.add("assistant", '{"name":"send","arguments":{"routing":{"target_id":"planner"},"type":"send","text":"plan"}}');
  st.add("user", "[reply to 2 · planner send] ok", "lead");
  st.add("user", "[from planner · msg 4] the plan is ready", "planner");
  ev({ type: "status", phase: "thinking", detail: { send_id: "b" } });
  ev({ type: "part_start", kind: "thinking", stream_id: "b1" });
  ev({ type: "part_delta", stream_id: "b1", text: "now the tests" });

  // the read the first call's end asked for lands while the next call thinks
  while (pg.t.fire() > 0) await drain();
  assert.ok(bubbles(pg.root).includes("the plan is ready"), `the planner's message is drawn while the next call runs: ${JSON.stringify(bubbles(pg.root))}`);
  assert.ok(dialogText(pg.root).includes("1 tool call"), "the stored send is drawn as its tool group");
  const dialog = pg.root.getElementById("dialog");
  const liveThought = dialog.querySelectorAll("details.think.live");
  assert.equal(liveThought.length, 1, "the running call's live thought is kept");
  // a closed box does not hold what is being written in it (#1520)
  openBox(liveThought[0]);
  assert.equal(liveThought[0].textContent.includes("now the tests"), true);
  assert.equal(dialog.children[dialog.children.length - 2], liveThought[0], "it stays after the rows drawn, before the status row");
  assert.equal(dialog.children[dialog.children.length - 1].dataset["part"], "live-status", "the status row is the last");

  // more of the running call still reaches the kept node
  ev({ type: "part_delta", stream_id: "b1", text: ", then docs" });
  assert.ok(liveThought[0].textContent.includes("now the tests, then docs"));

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
  let ack = () => {};
  const v = pg.mount((p) => (p["type"] === "send" ? new Promise((r) => (ack = r)) : st.answer(p)));
  await drain();
  pg.root.getElementById("text").value = "queued words";
  (pg.root.getElementById("send").onclick)();
  assert.equal(pg.root.getElementById("queue").textContent, "queued words", "the bubble is queued");
  // the message is stored; another client's pass starts: the redraw is not held back
  st.add("user", "queued words");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "z" } });
  while (pg.t.fire() > 0) await drain();
  assert.deepEqual(bubbles(pg.root), ["queued words"], "the stored row is drawn from the history, the bubble left the queue");
  assert.equal(pg.root.getElementById("queue").textContent, "", "no bubble waits in the queue");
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
  const send = (t) => {
    pg.root.getElementById("text").value = t;
    (pg.root.getElementById("send").onclick)();
  };
  send("M2");
  send("M3");
  await drain();
  assert.equal(pg.root.getElementById("queue").querySelectorAll(".queued").length, 2, "both wait, acked with their row ids");
  st.add("user", "M2");
  st.add("user", "M3");
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  // one `thinking` with the first message's send id, then done
  pg.emit({ type: "status", source: "lead", client_id: me, phase: "thinking", detail: { send_id: "m2" } });
  st.add("assistant", "answered both");
  pg.emit({ type: "status", source: "lead", client_id: me, phase: "done", detail: { send_id: "m2", reason: "ok" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(pg.root.getElementById("queue").querySelectorAll(".queued").length, 0, "both settled");
  assert.deepEqual(bubbles(pg.root), ["M2", "M3", "answered both"], "the history redraws with the reply");
  v.unmount();
});

test("the send-now button shows while a reply is generated and sends with force", async () => {
  const pg = page();
  const st = store();
  const sent = [];
  const v = pg.mount((p) => {
    if (p["type"] === "send") {
      sent.push(p);
      return new Promise(() => {});
    }
    return st.answer(p);
  });
  await drain();
  const now = pg.root.getElementById("sendnow");
  assert.equal(now.hidden, true, "hidden while nothing is generated");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "streaming", detail: { send_id: "n1" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(now.hidden, false, "offered while a reply is generated");
  pg.root.getElementById("text").value = "right now";
  (now.onclick)();
  assert.equal(sent.length, 1);
  assert.equal(sent[0]["force"], true);
  assert.equal(sent[0]["text"], "right now");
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
  st.add("assistant", '{"name":"send","arguments":{"routing":{"target_id":"files"},"type":"read"}}');
  st.add("user", "[reply to 2 · files read] contents", "lead");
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
  assert.equal(pg.root.getElementById("stop").hidden, false);
  // the end event is lost; the agent is idle now
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(pg.root.getElementById("stop").hidden, true, "no Stop for a call that ended");
  assert.equal(pg.root.getElementById("badge").dataset["state"], "idle");
  v.unmount();
});

test("a status answer that still names the ended call, its last rows being stored, leaves no Stop (#1424)", async () => {
  const pg = page();
  const st = store();
  let current = null;
  const v = pg.mount((p) => (p["type"] === "status" ? { current } : st.answer(p)));
  await drain();
  current = { send_id: "a", phase: "thinking", is_mine: false };
  pg.emit({ type: "status", source: "lead", client_id: "outside", phase: "thinking", detail: { send_id: "a" } });
  await drain();
  assert.equal(pg.root.getElementById("stop").hidden, false, "it runs");
  // the end is told, and the chat's own state names the call until its last rows are stored
  pg.emit({ type: "status", source: "lead", client_id: "outside", phase: "done", detail: { send_id: "a", reason: "ok" } });
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(pg.root.getElementById("stop").hidden, true, "no Stop for a call that ended");
  // the next call is drawn as running
  current = { send_id: "b", phase: "thinking", is_mine: false };
  pg.emit({ type: "status", source: "lead", client_id: "outside", phase: "thinking", detail: { send_id: "b" } });
  await drain();
  assert.equal(pg.root.getElementById("stop").hidden, false, "the next one runs");
  v.unmount();
});

test("a status answer that comes after a later read's says nothing (#1424)", async () => {
  const pg = page();
  const st = store();
  const held = [];
  let hold = false;
  const v = pg.mount((p) => {
    if (p["type"] !== "status" || !hold) return st.answer(p);
    const one = deferred();
    held.push(one);
    return one.promise;
  });
  await drain();
  hold = true;
  const says = (phase, id) => pg.emit({ type: "status", source: "lead", client_id: "outside", phase, detail: phase === "done" ? { send_id: id, reason: "ok" } : { send_id: id } });
  // the end of one call asks what runs; the next call begins and ends before that is answered
  says("done", "a");
  while (pg.t.fire() > 0) await drain();
  says("thinking", "b");
  await drain();
  says("done", "b");
  while (pg.t.fire() > 0) await drain();
  assert.equal(held.length, 3, "three reads are out");
  held[1].resolve({ current: null });
  held[2].resolve({ current: null });
  await drain();
  hold = false;
  held[0].resolve({ current: { send_id: "a", phase: "thinking", is_mine: false } });
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(pg.root.getElementById("stop").hidden, true, "the older answer showed no Stop");
  v.unmount();
});

test("queued sends and the draft survive switching away and back (#1249)", async () => {
  const pg = page();
  const st = store();
  const first = pg.mount((p) => (p["type"] === "send" ? { accepted: true, re: 1 } : st.answer(p)));
  await drain();
  const text = pg.root.getElementById("text");
  text.value = "M2";
  (pg.root.getElementById("send").onclick)();
  await drain();
  text.value = "half a thought";
  first.unmount();
  assert.equal(pg.kept.size, 1, "the page kept the model");
  // another agent's view comes and goes; this agent's view mounts again
  const second = pg.mount(st.answer);
  await drain();
  assert.equal(pg.root.getElementById("queue").querySelectorAll(".queued").length, 1, "the queued bubble is shown again");
  assert.equal(pg.root.getElementById("queue").textContent, "M2");
  // then its row is stored and read: it settles although the view that sent it was not mounted
  st.add("user", "M2");
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(pg.root.getElementById("queue").querySelectorAll(".queued").length, 0, "it settled by its stored row");
  assert.deepEqual(bubbles(pg.root), ["M2"]);
  second.unmount();
});

test("the draft is kept by the model while typing and drawn again by the next view (#1249)", async () => {
  const pg = page();
  const st = store();
  const first = pg.mount(st.answer);
  await drain();
  const model = pg.kept.get("lead");
  model.draft = "unsent words";
  first.unmount();
  pg.mount(st.answer);
  await drain();
  assert.equal(pg.root.getElementById("text").value, "unsent words");
});

test("the send button sends while the composer holds text, and stops only when it is empty (#1245)", async () => {
  const pg = page();
  const st = store();
  const sent = [];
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
  const text = pg.root.getElementById("text");
  const send = pg.root.getElementById("send");
  text.value = "next one";
  (send.onclick)();
  assert.deepEqual(sent.map((c) => c["type"]), ["send"], "the text is sent, not dropped by a Stop");
  (send.onclick)();
  assert.deepEqual(sent.map((c) => c["type"]), ["send", "stop"], "with an empty composer the same button stops");
  v.unmount();
});

test("the live status row: thinking, calling a target's verb while its reply is out; never stored; last in the conversation (#1250, #1327)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hi");
  const v = pg.mount(st.answer);
  await drain();
  const row = () => {
    const d = pg.root.getElementById("dialog");
    const e = d.querySelector('[data-part="live-status"]');
    return { text: e.textContent, hidden: e.hidden, last: d.children[d.children.length - 1] === e };
  };
  assert.equal(row().hidden, true, "idle: no row");
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  assert.deepEqual([row().text, row().hidden, row().last], ["thinking…", false, true]);
  // the pass ends, then its answer is stored and its calls go out
  const fire = async () => {
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  const call = (target, type) => JSON.stringify({ name: "send", arguments: { routing: { target_id: target }, type } });
  const state = () => pg.root.getElementById("state").dataset["state"];
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok", waits: true } });
  assert.deepEqual([state(), pg.root.getElementById("state").textContent], ["working", "waiting"], "said before the row of its calls is read (#1502)");
  st.add("assistant", `${call("files", "read")}\n${call("shell", "run")}\n${call("web", "fetch")}`);
  await fire();
  assert.deepEqual([row().text, row().hidden, row().last], ["calling files read… (+2)", false, true]);
  assert.equal(state(), "working", "not done while its calls run");
  assert.equal(pg.root.getElementById("state").textContent, "waiting");
  // the first reply wakes the next pass
  st.add("user", "[reply to 5 · files read · ↑2 · 1 of 3 in batch 2 · 2 still running]\nok", "lead");
  ev({ type: "status", phase: "thinking", detail: { send_id: "b" } });
  await fire();
  assert.equal(row().text, "thinking…");
  ev({ type: "status", phase: "done", detail: { send_id: "b", reason: "ok", waits: true } });
  st.add("assistant", '{"name":"done","arguments":{}}');
  await fire();
  assert.equal(row().text, "calling shell run… (+1)");
  // a call refused before it ran is told in a notice, a call a restart cut in the restart's
  st.rows.push({ id: 5, role: "user", kind: "notice", head: "[reply to - · web fetch · ↑2 · 3 of 3 in batch 2] refused", attributes: { source: "lead" } });
  st.rows.push({ id: 6, role: "user", kind: "notice", head: "[restart] the kernel stopped", attributes: { source: "lead" } });
  ev({ type: "status", phase: "thinking", detail: { send_id: "c" } });
  await fire();
  ev({ type: "status", phase: "done", detail: { send_id: "c", reason: "ok" } });
  await fire();
  assert.deepEqual([row().hidden, state()], [true, "done"], "nothing it called is out");
  // two calls refused with the answer that ended the work: the report says that none runs (#1358)
  st.rows.push({ id: 7, role: "assistant", kind: "msg", head: `${call("shell", "run")}\n${call("shell", "run")}\n{"name":"done","arguments":{}}` });
  ev({ type: "status", phase: "thinking", detail: { send_id: "r" } });
  await fire();
  ev({ type: "status", phase: "done", detail: { send_id: "r", reason: "ok" } });
  await fire();
  assert.equal(row().text, "calling shell run… (+1)", "no word of them yet");
  st.rows.push({ id: 8, role: "user", kind: "notice", head: "[reply to - · - - · ↑7]\n[malformed call — the other calls ran] line 1", attributes: { source: "lead" } });
  ev({ type: "status", phase: "thinking", detail: { send_id: "s" } });
  await fire();
  ev({ type: "status", phase: "done", detail: { send_id: "s", reason: "ok" } });
  await fire();
  assert.deepEqual([row().hidden, state()], [true, "done"], "refused calls are not waited for");
  // the report is one closed line, its text beneath it (#1452)
  const report = pg.root.querySelector(".report"), said = report.children.map((c) => c.textContent);
  assert.deepEqual([report.open === true, ...said], [false, "1 broken callthe other calls ran", "[malformed call — the other calls ran] line 1"]);
  ev({ type: "status", phase: "thinking", detail: { send_id: "d" } });
  // a stored reply row arrives, the pass ends: the row is gone
  ev({ type: "part_start", kind: "text", stream_id: "t1" });
  ev({ type: "part_delta", stream_id: "t1", text: "the answer" });
  assert.equal(row().last, true, "a live part joins before the status row");
  ev({ type: "part_end", stream_id: "t1" });
  st.add("assistant", "the answer");
  ev({ type: "status", phase: "done", detail: { send_id: "d", reason: "ok" } });
  while (pg.t.fire() > 0) await drain();
  assert.equal(row().hidden, true, "gone after the reply");
  assert.ok(bubbles(pg.root).includes("the answer"));
  assert.equal(row().last, true, "the status row stays last after the history redraw");
  // how a pass ended is told whoever woke it: this page's own is stopped, a worker's then ends well
  // with a call out, and the next one of the worker's is stopped
  const theirs = (p) => ev({ client_id: "worker", ...p });
  ev({ type: "status", phase: "thinking", detail: { send_id: "e" } });
  ev({ type: "status", phase: "done", detail: { send_id: "e", reason: "cancelled" } });
  await fire();
  assert.equal(state(), "failed");
  theirs({ type: "status", phase: "thinking", detail: { send_id: "f" } });
  await fire();
  theirs({ type: "status", phase: "done", detail: { send_id: "f", reason: "ok" } });
  st.rows.push({ id: 10, role: "assistant", kind: "msg", head: call("shell", "run") });
  await fire();
  assert.deepEqual([row().text, state()], ["calling shell run…", "working"]);
  // another agent's reply to this chat was refused: no pass of its own
  theirs({ type: "status", phase: "failed", detail: { reason: "error", error: "no" } });
  await fire();
  assert.equal(state(), "working");
  theirs({ type: "status", phase: "thinking", detail: { send_id: "g" } });
  await fire();
  theirs({ type: "status", phase: "done", detail: { send_id: "g", reason: "cancelled" } });
  await fire();
  assert.deepEqual([row().hidden, state()], [true, "failed"], "a stopped chain waits for no reply");
  // paused and resumed: no pass ended, so the last end stands
  theirs({ client_id: "lead", type: "status", phase: "paused", detail: {} });
  theirs({ client_id: "lead", type: "status", phase: "idle", detail: {} });
  await fire();
  assert.deepEqual([row().hidden, state()], [true, "failed"]);
  v.unmount();
});

test("an answer of text alone ends the pass: working while a reply is still out, done with none out (#1359)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hi");
  const v = pg.mount(st.answer);
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });
  const fire = async () => {
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  const state = () => pg.root.getElementById("state").dataset["state"];
  const ended = async (id, answer) => {
    ev({ type: "status", phase: "thinking", detail: { send_id: id } });
    ev({ type: "status", phase: "done", detail: { send_id: id, reason: "ok" } });
    st.add("assistant", answer);
    await fire();
  };
  // a call goes out; the next answer is text alone while its reply is on its way
  await ended("a", JSON.stringify({ name: "send", arguments: { routing: { target_id: "shell" }, type: "run" } }));
  assert.equal(state(), "working");
  await ended("b", "Waiting for the job.");
  assert.equal(state(), "working", "a reply is still out");
  assert.ok(bubbles(pg.root).includes("Waiting for the job."), "the text is a message");
  // the reply lands; the answer to it is text alone
  st.add("user", "[reply to 5 \u00b7 shell run \u00b7 \u21912 \u00b7 1 of 1 in batch 2]\nok", "lead");
  await ended("c", "All finished.");
  assert.equal(state(), "done", "nothing it called is out");
  assert.equal(bubbles(pg.root).at(-1), "All finished.", "the last row is the answer, as a message");
  v.unmount();
});

test("the line over the composer counts the open questions (#1260), and the live status row says 'waiting on job N' while a started job runs (#1250)", async () => {
  const pg = page();
  const st = store();
  let open = true;
  const v = pg.mount((p) => (p["type"] === "inquiries" ? { inquiries: open ? [{ re: 3, text: "which?", kind: "text", ts: 1 }] : [] } : st.answer(p)));
  await drain();
  const e = () => {
    const n = pg.root.getElementById("dialog").querySelector('[data-part="live-status"]');
    return { text: n.textContent, hidden: n.hidden };
  };
  const count = pg.root.getElementById("asks");
  assert.deepEqual([count.textContent, count.hidden, e().hidden], ["1 question for you", false, true]);
  open = false;
  pg.emit({ type: "inquiry_closed", asker: "lead" });
  await drain();
  assert.deepEqual([count.hidden, e().hidden], [true, true]);
  st.add("user", '[reply to 2 · shell run]\n{"job_id":12,"status":"running"}');
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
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
  const dialog = pg.root.getElementById("dialog");
  const down = pg.root.getElementById("down");
  const model = pg.kept.get("lead");
  assert.equal(down.hidden, true, "at the end: no control");
  assert.equal(model.following, true);
  // the reader scrolls up from the end (#1289: a scroll up is what stops following)
  dialog.scrollHeight = 2000;
  dialog.clientHeight = 400;
  dialog.scrollTop = 1600;
  dialog.fire("scroll");
  assert.equal(model.following, true);
  dialog.scrollTop = 100;
  dialog.fire("scroll");
  assert.equal(model.following, false);
  assert.equal(down.hidden, false, "the control shows");
  (down.onclick)();
  assert.equal(model.following, true);
  assert.equal(dialog.scrollTop, 2000, "jumped to the end");
  assert.equal(down.hidden, true);
  v.unmount();
});

test("a small scroll up during a pass holds: head changes move nothing, the view goes to the end only when content below grows while following (#1289)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  const v = pg.mount(st.answer);
  await drain();
  const dialog = pg.root.getElementById("dialog");
  const down = pg.root.getElementById("down");
  const model = pg.kept.get("lead");
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });
  // at the end of a long dialog, following
  dialog.scrollHeight = 2000;
  dialog.clientHeight = 400;
  dialog.scrollTop = 1600;
  dialog.fire("scroll");
  assert.equal(model.following, true);
  assert.equal(dialog.style.overflowAnchor, "none", "rows that leave the top do not move the view off its end");
  // the reader scrolls up 10 px, inside the old 48 px zone
  dialog.fire("wheel");
  dialog.scrollTop = 1590;
  dialog.fire("scroll");
  assert.equal(model.following, false, "any scroll up stops following");
  assert.equal(down.hidden, false);
  assert.equal(dialog.style.overflowAnchor, "", "the rows on the reader's screen keep their place");
  // the pass's head changes (phase, the live status row) move nothing
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  ev({ type: "status", phase: "streaming", detail: { send_id: "a" } });
  await drain();
  pg.mutate();
  assert.equal(dialog.scrollTop, 1590, "the view stays where the reader put it");
  // content grows below while scrolled up: still there
  dialog.scrollHeight = 2100;
  pg.mutate();
  assert.equal(dialog.scrollTop, 1590);
  // the down control: the end, following again
  (down.onclick)();
  assert.equal(dialog.scrollTop, 2100, "jumped to the end");
  dialog.scrollTop = 1700;
  dialog.fire("scroll");
  assert.equal(model.following, true);
  // following: a head change alone moves nothing, content that grew below brings the end
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  await drain();
  pg.mutate();
  assert.equal(dialog.scrollTop, 1700, "no growth, no jump");
  dialog.scrollHeight = 2200;
  pg.mutate();
  assert.equal(dialog.scrollTop, 2200, "the new row's end");
  v.unmount();
});

test("a read the socket cut leaves the chat as drawn; the reconnect after it reads the rows again", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  st.add("assistant", "hi there");
  let cut = false;
  const v = pg.mount((p) => (cut && (p.type === "history" || p.type === "rows") ? { error: "the page's socket closed before the answer came", reason: "transport_error" } : st.answer(p)));
  await drain();
  const dialog = pg.root.getElementById("dialog");
  assert.ok(dialog.textContent.includes("hi there"));
  // the socket comes back and closes again while the rows are read
  cut = true;
  pg.reconnect();
  await drain();
  assert.ok(dialog.textContent.includes("hi there"), "a failed read is no empty chat");
  cut = false;
  st.add("assistant", "and one more");
  pg.reconnect();
  await drain();
  assert.ok(dialog.textContent.includes("hi there") && dialog.textContent.includes("and one more"));
  v.unmount();
});

test("an answered question's card goes once its answer is drawn as a message: it does not stay under the newer rows", async () => {
  const pg = page();
  const st = store();
  st.add("user", "ask me");
  let open = [{ re: 4, text: "which one?", kind: "text", ts: 1 }];
  const v = pg.mount((p) => (p.type === "inquiries" ? { inquiries: open } : p.type === "send" ? { accepted: true, re: 9 } : st.answer(p)));
  await drain();
  const cards = () => pg.root.getElementById("dialog").querySelectorAll(".inq").length;
  assert.equal(cards(), 1, "the open question");
  const card = pg.root.getElementById("dialog").querySelectorAll(".inq")[0];
  card.querySelectorAll("input")[0].value = "the red one";
  open = [];
  card.querySelectorAll("button").at(-1).onclick();
  await drain();
  assert.equal(card.dataset.state, "answered");
  assert.equal(cards(), 1, "until its answer is stored");
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  st.add("user", `[from ${me} · re 4]\nthe red one`, me);
  st.add("assistant", "red it is");
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.deepEqual(bubbles(pg.root), ["ask me", "the red one", "red it is"]);
  assert.equal(cards(), 0, "the answer is in the chat, the card is not under it");
  // another question asked after it is its own card
  open = [{ re: 12, text: "how many?", kind: "text", ts: 2 }];
  pg.emit({ type: "inquiry_opened", re: 12, asker: "lead", holder: "lead", source: "lead", open: 1 });
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(cards(), 1);
  v.unmount();
});

test("the browser takes the view up while a bubble is put in again: the chat still follows; a reader's own move stops it (#1497)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  const v = pg.mount(st.answer);
  await drain();
  const dialog = pg.root.getElementById("dialog");
  const model = pg.kept.get("lead");
  dialog.scrollHeight = 2000;
  dialog.clientHeight = 400;
  dialog.scrollTop = 1600;
  dialog.fire("scroll");
  // the sent message's bubble leaves and its stored row comes: shorter for a moment, the view is moved up by the
  // browser (Safari), then longer than before, and no scroll is told
  dialog.scrollTop = 1490;
  dialog.scrollHeight = 2120;
  pg.mutate();
  assert.deepEqual([dialog.scrollTop, model.following], [2120, true], "at the new end");
  dialog.scrollTop = 1720;
  dialog.fire("scroll");
  assert.equal(model.following, true);
  // the same move told as a scroll, the rows as high as before
  dialog.scrollTop = 1665;
  dialog.fire("scroll");
  assert.deepEqual([dialog.scrollTop, model.following], [2120, true], "back at the end");
  dialog.scrollTop = 1720;
  dialog.fire("scroll");
  // the reader's wheel, not told as a scroll yet when the next words come
  dialog.fire("wheel");
  dialog.scrollTop = 1600;
  dialog.scrollHeight = 2200;
  pg.mutate();
  assert.deepEqual([dialog.scrollTop, model.following], [1600, false], "where the reader put it");
  v.unmount();
});

test("a box that changes size keeps the end while following; scrolled up it moves nothing", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  const v = pg.mount(st.answer);
  await drain();
  const dialog = pg.root.getElementById("dialog");
  const model = pg.kept.get("lead");
  dialog.scrollHeight = 2000;
  dialog.clientHeight = 400;
  dialog.scrollTop = 1600;
  dialog.fire("scroll");
  assert.equal(model.following, true);
  // a wider box: the text takes fewer lines, and the browser moves the view short of the new end
  dialog.scrollHeight = 1500;
  dialog.scrollTop = 1010;
  pg.resize();
  assert.equal(dialog.scrollTop, 1500, "the end again");
  dialog.scrollTop = 1100;
  dialog.fire("scroll");
  assert.equal(model.following, true, "a resize is not the reader's scroll");
  // scrolled up by the reader: a resize leaves the view where it is
  dialog.scrollTop = 700;
  dialog.fire("scroll");
  dialog.scrollHeight = 1800;
  pg.resize();
  assert.deepEqual([dialog.scrollTop, model.following], [700, false]);
  v.unmount();
});

test("scrolled up when the view went: the same place when it is mounted again", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  const first = pg.mount(st.answer);
  await drain();
  const model = pg.kept.get("lead");
  const was = pg.root.getElementById("dialog");
  was.scrollHeight = 2000;
  was.clientHeight = 400;
  was.scrollTop = 1600;
  was.fire("scroll");
  was.scrollTop = 900;
  was.fire("scroll");
  assert.equal(model.following, false);
  first.unmount();
  // the new dialog is empty, its end is its top, until the rows are drawn
  const again = pg.mount((p) => {
    const dialog = pg.root.getElementById("dialog");
    if (p.type === "history") {
      dialog.scrollHeight = 400;
      dialog.clientHeight = 400;
      dialog.scrollTop = 0;
      dialog.fire("scroll");
    }
    return st.answer(p);
  });
  await drain();
  const dialog = pg.root.getElementById("dialog");
  assert.deepEqual([dialog.scrollTop, model.following], [900, false]);
  again.unmount();
});

test("a chat's own job and monitor show in its head, from its own calls' replies; a press lists them, read where they run; they leave when the job's end is read (#1290)", async () => {
  const pg = page();
  const st = store();
  const started = Date.now() / 1000 - 65;
  // the agent the calls went to: its own rows of what runs there (job 8 and monitor 10 are another chat's)
  const shell = {
    jobs: {
      7: { job_id: 7, status: "running", exit_code: null, started_at: started, command: "sleep", args: ["30"], last_line: "tick 3", pty: false },
      8: { job_id: 8, status: "running", exit_code: null, started_at: started, command: "make", args: [], last_line: "", pty: false },
    },
    monitors: [
      { monitor_id: 9, job_id: 7, notify: "lead", match: "ERROR", label: null, status: "running" },
      { monitor_id: 10, job_id: 8, notify: "other", match: null, label: null, status: "running" },
    ],
  };
  const reads = [];
  const services = {
    jobs: (id, jobId) => {
      reads.push(`status ${id} ${jobId}`);
      return Promise.resolve(id === "shell" && shell.jobs[jobId] ? { jobs: [shell.jobs[jobId]] } : { error: "no line", reason: "unauthorized" });
    },
    monitors: (id) => (reads.push(`monitors ${id}`), Promise.resolve(id === "shell" ? { monitors: shell.monitors } : { error: "no line", reason: "unauthorized" })),
  };
  st.add("user", "run the build");
  st.add("assistant", '{"name":"send","arguments":{"routing":{"target_id":"shell"},"type":"start","command":"sleep","args":["30"]}}');
  st.add("user", '[reply to 3 · shell start]\n{"job_id":7,"status":"running","pty":false}');
  st.add("user", '[reply to 4 · shell monitor]\n{"monitor_id":9,"job_id":7,"notify":"lead","match":"ERROR","every":null,"tail":null,"label":null}');
  // a person's typed reply is plain text, never a call of the chat's own
  st.add("user", '[reply to 1 · shell start]\n{"job_id":8,"status":"running"}', "web_x");
  const v = pg.mount(st.answer, undefined, services);
  await drain();
  const head = pg.root.getElementById("runs");
  const list = pg.root.getElementById("runslist");
  assert.equal(head.textContent, "1 job · 1 monitor", "its own job and monitor, not another chat's, not a person's typed reply");
  assert.equal(head.hidden, false);
  assert.equal(list.hidden, true, "the list is closed until pressed");
  assert.deepEqual([...reads].sort(), ["monitors shell", "status shell 7"], "read where they run, once");
  // a press opens the list: the job's own row (command, run time, state, last line), what the monitor watches
  head.onclick();
  await drain();
  assert.equal(list.hidden, false);
  assert.equal(head.attrs["aria-expanded"], "true");
  assert.deepEqual(list.children.map((n) => n.textContent), ["job 7 on shell · sleep 30 · 1m · running · tick 3", "monitor 9 on shell · job 7 · match 'ERROR'"]);
  // a pass that changes nothing it runs reads nothing where it runs
  const before = reads.length;
  st.add("assistant", "still building");
  pg.emit({ type: "done", source: "lead" });
  while (pg.t.fire() > 0) await drain();
  assert.equal(reads.length, before);
  // the job's end message is read: the job ends, its monitor with it, and the head shows nothing
  st.add("user", '[exec job 7 ended] {"job_id":7,"status":"done","exit_code":0}');
  pg.emit({ type: "done", source: "lead" });
  while (pg.t.fire() > 0) await drain();
  assert.equal(head.hidden, true, "nothing left: no count");
  assert.equal(list.hidden, true, "and no list");
  assert.equal(reads.length, before, "nothing it runs is left to read");
  assert.equal(pg.t.intervals, 1, "no timer of its own: the clock's tick only");
  v.unmount();
});

test("what ended where it runs leaves: a job whose own row says so (its end message never came), a job its agent holds no more (a restart), a monitor its agent holds dead; a remount keeps it ended (#1290)", async () => {
  const pg = page();
  const st = store();
  const shell = {
    jobs: { 7: { job_id: 7, status: "done", exit_code: 0, started_at: 1 }, 8: { job_id: 8, status: "running", exit_code: null, started_at: 1 } },
    monitors: [{ monitor_id: 9, job_id: 8, notify: "lead", match: null, label: null, status: "dead", error: "refused" }],
  };
  const services = {
    // job 6 is not in the agent's table any more (the kernel restarted): `not_found`, naming it
    jobs: (id, jobId) => Promise.resolve(shell.jobs[jobId] ? { jobs: [shell.jobs[jobId]] } : { error: `no job ${jobId}`, reason: "not_found", job_id: jobId }),
    monitors: () => Promise.resolve({ monitors: shell.monitors }),
  };
  st.add("user", '[reply to 2 · shell start]\n{"job_id":6,"status":"running","pty":false}');
  st.add("user", '[reply to 3 · shell start]\n{"job_id":7,"status":"running","pty":false}');
  st.add("user", '[reply to 4 · shell start]\n{"job_id":8,"status":"running","pty":false}');
  st.add("user", '[reply to 5 · shell monitor]\n{"monitor_id":9,"job_id":8,"notify":"lead","match":null}');
  const v = pg.mount(st.answer, undefined, services);
  await drain();
  assert.equal(pg.root.getElementById("runs").textContent, "1 job", "job 6 is gone, job 7 ended, monitor 9 is dead");
  v.unmount();
  const w = pg.mount(st.answer, undefined, services);
  await drain();
  assert.equal(pg.root.getElementById("runs").textContent, "1 job", "the rows drawn again count what ended no more");
  w.unmount();
});

test("a job whose chat's chain had ended ends by its late row: the row's whole text is read, its second line names the job (#1290)", async () => {
  const pg = page();
  const st = store();
  st.add("user", '[reply to 3 · shell start]\n{"job_id":7,"status":"running","pty":false}');
  // the whole texts the chat's `rows` holds, by id (a row cut short in its head)
  const whole = new Map();
  const answer = (p) =>
    p["type"] === "rows"
      ? { rows: st.rows.filter((r) => r.id > (p["after"] || 0) && whole.has(r.id)).map((r) => ({ id: r.id, role: r.role, content: whole.get(r.id) })), next: null }
      : st.answer(p);
  const services = { jobs: (id, jobId) => Promise.resolve({ jobs: [{ job_id: jobId, status: "running" }] }), monitors: () => Promise.resolve({ monitors: [] }) };
  const v = pg.mount(answer, undefined, services);
  await drain();
  const head = pg.root.getElementById("runs");
  assert.equal(head.textContent, "1 job");
  // the chat was stopped after its `start`: the job's end message is kept as a late row, under its own first line
  const text = "[late reply — answered a call of a chain that has ended; recorded, not acted on]\n[exec job 7 ended] " + JSON.stringify({ job_id: 7, status: "done", exit_code: 0, lines: 3 });
  const id = st.rows.length + 1;
  st.rows.push({ id, role: "user", kind: "late", head: text.replace(/\n/g, " ").slice(0, 120), bytes: text.length });
  whole.set(id, text);
  pg.emit({ type: "done", source: "lead" });
  while (pg.t.fire() > 0) await drain();
  assert.equal(head.hidden, true, "the late row ended the job");
  v.unmount();
});

test("the head shows the running total of the newest priced row, and an assistant bubble its pass cost (#970)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  st.rows.push({ id: 2, role: "assistant", head: "hi there", kind: "msg", attributes: { cost: { usd: 0.0123, running: { usd: 0.0123 } } } });
  const m = pg.mount(st.answer);
  await drain();
  const cost = pg.root.getElementById("cost");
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

test("the line under the conversation says what the chat runs on, and follows its record and its answers", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  const says = { id: "lead", display_name: "Lead", provider_id: "p", parent_id: "home", backend: "openai_backend", model: "big-1", context_window: 32768 };
  const m = pg.mount(st.answer, () => ({ ...says }));
  await drain();
  const parts = () => pg.root.getElementById("on").children.map((n) => [n.dataset.part, n.textContent]);
  assert.deepEqual(parts(), [["backend", "openai"], ["model", "big-1"]]);
  st.rows.push({ id: 2, role: "assistant", head: "hi there", kind: "msg", attributes: { window: { prompt: 100, cache_read: 900 }, used: { running: { total: { prompt: 100, completion: 24, cache_read: 900 } } } } });
  pg.emit({ type: "done", source: "lead" });
  while (pg.t.fire() > 0) await drain();
  assert.deepEqual(parts().slice(2), [["context", "context 1k of 33k"], ["tokens", "1k tokens"], ["cache", "cache 90%"]]);
  m.unmount();
});

test("the line of a run of tool calls shows its cost, and moves when a later call joins the run", async () => {
  const pg = page();
  const st = store();
  const call = (id, usd) => ({ id, role: "assistant", kind: "msg", head: JSON.stringify({ name: "send", arguments: { routing: { target_id: "files" }, type: "read" } }), attributes: { cost: { usd, running: { usd } } } });
  st.add("user", "hello");
  st.rows.push(call(2, 0.012));
  const m = pg.mount(st.answer);
  await drain();
  assert.ok(dialogText(pg.root).includes("$0.012"), dialogText(pg.root));
  st.rows.push(call(3, 0.03));
  pg.emit({ type: "done", source: "lead" });
  while (pg.t.fire() > 0) await drain();
  assert.ok(dialogText(pg.root).includes("$0.042"), dialogText(pg.root));
  m.unmount();
});

// #1310: the message a running call answers is a stored row: a view opened meanwhile draws it once, whole.
test("a view opened while its call runs draws the message once, from its row", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  const current = { phase: "streaming", send_id: "s1", is_mine: true, text: "hello", text_so_far: "hi th" };
  pg.mount((p) => (p["type"] === "status" ? { current } : st.answer(p)));
  await drain();
  assert.deepEqual(bubbles(pg.root), ["hello", "hi th"]);
});

// #1327: the socket closed before a send's ack: the rows say whether the message came
test("a send the socket cut settles by its stored row; one that never came is back in the composer with the reason", async () => {
  const pg = page();
  const st = store();
  const cut = { error: "the page's socket closed before the answer came", reason: "transport_error", hint: "the page reconnects on its own; send it again" };
  const v = pg.mount((p) => (p["type"] === "send" ? cut : st.answer(p)));
  await drain();
  const text = pg.root.getElementById("text");
  const queue = () => pg.root.getElementById("queue").textContent;
  const settle = async () => {
    pg.reconnect();
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  const say = async (t) => {
    text.value = t;
    pg.root.getElementById("send").onclick();
    await drain();
  };
  // a history row holds the head of the text, its newlines flattened
  await say("it\ncame");
  assert.equal(queue(), "it\ncame", "not known yet: it waits for the reconnect");
  st.add("user", "it came");
  await settle();
  assert.deepEqual([queue(), text.value, bubbles(pg.root)], ["", "", ["it came"]]);
  assert.ok(!dialogText(pg.root).includes("closed before"), "it came: no error is said");
  await say("lost");
  await settle();
  assert.deepEqual([queue(), text.value], ["", "lost"]);
  assert.ok(dialogText(pg.root).includes("send it again"), "the reason stands after the rows are drawn again");
  v.unmount();
});

test("a refused send puts its text back in the composer", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount((p) => (p["type"] === "send" ? { error: "no line", reason: "not_allowed" } : st.answer(p)));
  await drain();
  const text = pg.root.getElementById("text");
  text.value = "an order";
  pg.root.getElementById("send").onclick();
  await drain();
  assert.equal(text.value, "an order");
  assert.equal(pg.root.getElementById("queue").textContent, "");
  v.unmount();
});

// #1365: the field is as high as its text by the box around it, never set to a height to be measured
test("the composer's box holds the field's text as it is typed, sent and handed back; a key sets no height", async () => {
  const pg = page();
  const st = store();
  const refuse = { on: true };
  const v = pg.mount((p) => (p["type"] === "send" && refuse.on ? { error: "no line", reason: "not_allowed" } : st.answer(p)));
  await drain();
  const text = pg.root.getElementById("text");
  const grow = pg.root.getElementById("grow");
  const heights = [];
  Object.defineProperty(text.style, "height", { set: (h) => heights.push(h), get: () => "" });
  assert.equal(grow.dataset["text"], "");
  text.value = "one\ntwo";
  text.fire("input");
  assert.equal(grow.dataset["text"], "one\ntwo", "the box holds what the field holds");
  text.value = "one";
  text.fire("input");
  assert.equal(grow.dataset["text"], "one", "and gives a removed line back");
  text.value = "one\ntwo\nthree";
  text.fire("input");
  pg.root.getElementById("send").onclick();
  assert.equal(grow.dataset["text"], "", "a sent text leaves one line");
  await drain();
  assert.equal(text.value, "one\ntwo\nthree", "the refused text is back");
  assert.equal(grow.dataset["text"], "one\ntwo\nthree", "at its own height");
  assert.deepEqual(heights, [], "no height was set on the field");
  v.unmount();
});

// #1327: a redraw from the stored rows keeps the nodes of what did not change
test("a redraw while the agent works keeps an opened call and thought, and an embedded view stays mounted", async () => {
  const pg = page();
  const st = store();
  const call = (target, type) => JSON.stringify({ name: "send", arguments: { routing: { target_id: target }, type } });
  const long = Array.from({ length: 30 }, (_, i) => `line ${i}`).join(" ");
  st.add("user", "go");
  st.add("assistant", `${call("files", "read")}\n${call("shell", "run")}`);
  st.add("user", `[reply to 9 · files read · ↑2 · 1 of 2 in batch 2 · 1 still running]\n${long.replace(/ line/g, "\nline")}`, "lead");
  st.add("assistant", "looked");
  st.rows[3].has_thinking = true;
  let mounts = 0;
  const v = pg.mount(
    (p) => (p["type"] === "rows" ? { rows: [{ id: 4, thinking: "a thought" }], next: null } : st.answer(p)),
    undefined,
    { mount: () => (mounts++, () => void mounts--) },
  );
  await drain();
  const pass = async () => {
    pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "a" } });
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  st.rows.push({ id: 5, role: null, kind: "embed", head: "panel" });
  await pass();
  assert.equal(mounts, 1);
  const dialog = pg.root.getElementById("dialog");
  const tools = dialog.querySelector("details.tools"), think = dialog.querySelector("details.think"), card = dialog.querySelector(".card");
  openBox(tools);
  openBox(think);
  const more = tools.querySelector(".more");
  more.onclick();
  // the slow call's reply is stored: its group shows it, in the same node
  st.rows.push({ id: 6, role: "user", kind: "msg", head: "[reply to 10 · shell run · ↑2 · 2 of 2 in batch 2]\nbuilt", attributes: { source: "lead" } });
  await pass();
  assert.ok(dialog.querySelector("details.tools") === tools && tools.textContent.includes("built"), "the group is the same node, with the new reply");
  assert.ok(tools.querySelector(".more") === more && more.textContent === "show less", "the opened text stays open");
  assert.ok(dialog.querySelector("details.think") === think, "the thought's node stays");
  assert.ok(dialog.querySelector(".card") === card && mounts === 1, "the embedded view was not mounted again");
  v.unmount();
});

// #339, #1327: the person takes a card out from the card, a deleted agent's too
test("a card's ✕ calls the chat's unembed for its agent; the card goes when the stored row is read, and a refusal is said and keeps it", async () => {
  const pg = page();
  const st = store();
  st.add("user", "show it");
  st.rows.push({ id: 2, role: null, kind: "embed", head: "panel" });
  let refuse = true, mounts = 0;
  const mount = () =>
    pg.mount(
      (p) => {
        if (p["type"] !== "unembed") return st.answer(p);
        if (refuse) return { error: "unembed: not allowed", hint: "ask the lead" };
        st.rows.push({ id: st.rows.length + 1, role: null, kind: "unembed", head: p["id"] });
        return { unembedded: p["id"] };
      },
      undefined,
      { mount: () => (mounts++, () => void mounts--) },
    );
  let v = mount();
  await drain();
  const dialog = pg.root.getElementById("dialog");
  const x = () => dialog.querySelector('[data-part="card-remove"]');
  assert.deepEqual([dialog.querySelectorAll(".card").length, mounts, x().textContent, x().title], [1, 1, "✕", "take this card out of the chat"]);
  const settle = async () => {
    await drain();
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  x().onclick();
  await settle();
  assert.deepEqual(pg.calls.filter((c) => c["type"] === "unembed"), [{ type: "unembed", id: "panel" }]);
  assert.equal(dialog.querySelectorAll(".card").length, 1, "a refused removal keeps the card");
  assert.match(dialogText(pg.root), /✕ unembed: not allowed — ask the lead/);
  refuse = false;
  x().onclick();
  await settle();
  assert.deepEqual([dialog.querySelectorAll(".card").length, mounts], [0, 0], "the card is out and its view was taken down");
  v.unmount();
  // the page loaded again reads the same rows: the card stays out, until a later row shows it again
  const drawn = () => pg.root.getElementById("dialog").querySelectorAll(".card").length;
  v = mount();
  await settle();
  assert.deepEqual([drawn(), mounts], [0, 0], "loaded again, the card is still out");
  v.unmount();
  st.rows.push({ id: st.rows.length + 1, role: null, kind: "embed", head: "panel" });
  v = mount();
  await settle();
  assert.deepEqual([drawn(), mounts], [1, 1], "embedded again, it is back once");
  v.unmount();
});

// a long chat opened after eight reads one after another, its whole texts among them (#1509)
test("a long chat opens with its newest messages, whole, after two rounds of reads; the older ones follow, and no whole row is read twice", async () => {
  const pg = page();
  const st = store();
  const text = (i) => `message ${i} ` + "and more ".repeat(20).trim();
  for (let i = 1; i <= 200; i++) st.add("user", text(i));
  const rounds = [], read = [];
  let asked = [];
  const v0 = (p) => {
    asked.push(p.type);
    if (p.type === "history" && typeof p.limit === "number") {
      const upto = p.before === undefined ? st.rows : st.rows.filter((r) => r.id < p.before);
      const rows = upto.slice(-p.limit).map((r) => ({ ...r, head: r.head.slice(0, 120), bytes: r.head.length }));
      return { rows, total: st.rows.length };
    }
    if (p.type === "rows") {
      const rows = st.rows.filter((r) => r.id > p.after).slice(0, p.limit);
      read.push(...rows.map((r) => r.id));
      return { rows: rows.map((r) => ({ id: r.id, role: r.role, content: r.head })), next: rows.length > 0 && rows[rows.length - 1].id < st.rows.length ? rows[rows.length - 1].id : null };
    }
    return st.answer(p);
  };
  // an answer comes a round later: what is asked in one round waits for nothing in it
  const gates = [];
  const slow = (p) => new Promise((done) => gates.push(() => done(v0(p))));
  let v = pg.mount(slow);
  const shown = () => bubbles(pg.root);
  for (let i = 0; i < 12 && shown().length === 0; i++) {
    await drain();
    asked = [];
    gates.splice(0).forEach((g) => g());
    rounds.push(asked);
    await drain();
  }
  assert.ok(rounds[0].includes("history") && rounds.length === 2 && rounds[1].includes("rows"), JSON.stringify(rounds));
  assert.deepEqual([shown().length, shown().at(-1)], [60, text(200)], "whole from the first drawing");
  for (let i = 0; i < 12; i++) {
    gates.splice(0).forEach((g) => g());
    await drain();
  }
  assert.deepEqual([shown().length, shown()[0], shown().at(-1)], [200, text(1), text(200)]);
  assert.equal(new Set(read).size, 200);
  const inBoot = read.length;
  v.unmount();
  // opened again: only what is new is read whole
  st.add("user", text(201));
  v = pg.mount(v0);
  await drain();
  await drain();
  assert.deepEqual([shown().length, shown().at(-1)], [201, text(201)]);
  assert.deepEqual([...new Set(read.slice(inBoot))], [201]);
  assert.equal(read.filter((id) => id !== 201).length, 200, "each whole row once");
  v.unmount();
});

test("a chat that was short when it opened keeps its newest 300 rows as it grows", async () => {
  const pg = page();
  const st = store();
  st.add("user", "m1");
  const v = pg.mount((p) => {
    const r = st.answer(p);
    return p["type"] === "history" && typeof p["limit"] === "number" ? { ...r, rows: r.rows.slice(-p["limit"]), total: st.rows.length } : r;
  });
  await drain();
  for (let i = 2; i <= 200; i++) st.add(i % 2 ? "user" : "assistant", `m${i}`);
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "a" } });
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(bubbles(pg.root).length, 200);
  v.unmount();
});

test("scrolled up, the oldest rows drawn stay when newer ones come", async () => {
  const pg = page();
  const st = store();
  for (let i = 1; i <= 300; i++) st.add("user", `m${i}`);
  const v = pg.mount((p) => {
    const r = st.answer(p);
    return p["type"] === "history" && typeof p["limit"] === "number" ? { ...r, rows: r.rows.slice(-p["limit"]), total: st.rows.length } : r;
  });
  await drain();
  const dialog = pg.root.getElementById("dialog");
  dialog.scrollHeight = 2000;
  dialog.clientHeight = 400;
  dialog.scrollTop = 1600;
  dialog.fire("scroll");
  dialog.scrollTop = 100;
  dialog.fire("scroll");
  st.add("user", "m301");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "a" } });
  while (pg.t.fire() > 0) await drain();
  await drain();
  const shown = bubbles(pg.root);
  assert.deepEqual([shown[0], shown[shown.length - 1]], ["m1", "m301"]);
  v.unmount();
});

// two answers close together: the read asked for by the first one's end answers after the second one ended too, without its
// row, which is stored a moment later (#1327)
test("two answers that end close together are both drawn, though the read between them holds only the first", async () => {
  const pg = page();
  const st = store();
  let hold = null;
  const v = pg.mount((p) => (hold && p["type"] === "history" && p["after"] !== undefined ? hold.promise.then(() => hold.rows) : st.answer(p)));
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });
  const says = (sid, text) => {
    ev({ type: "status", phase: "thinking", detail: { send_id: sid } });
    ev({ type: "part_start", kind: "text", stream_id: `${sid}1` });
    ev({ type: "part_delta", stream_id: `${sid}1`, text });
    ev({ type: "part_end", stream_id: `${sid}1` });
    ev({ type: "status", phase: "done", detail: { send_id: sid, reason: "ok" } });
  };
  st.add("user", "list twice");
  while (pg.t.fire() > 0) await drain();
  says("a", "Listing now.");
  st.add("assistant", "Listing now.");
  // the read after the first answer: what is stored then, told once the second answer ended
  hold = { ...deferred(), rows: st.answer({ type: "history", after: 0 }) };
  pg.t.fire();
  await drain();
  says("b", "Both calls are back.");
  hold.resolve();
  await drain();
  hold = null;
  st.add("assistant", "Both calls are back.");
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.deepEqual(bubbles(pg.root).slice(-2), ["Listing now.", "Both calls are back."]);
  v.unmount();
});

// an older read of the stored rows that answers after a newer one draws nothing: its rows are the older ones
test("a read of the stored rows that answers late never takes a newer drawing away", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  let late = null;
  const v = pg.mount((p) => {
    if (late !== null && !late.taken && p["type"] === "history") {
      late.taken = true;
      const was = st.answer(p);
      return late.promise.then(() => was);
    }
    return st.answer(p);
  });
  await drain();
  while (pg.t.fire() > 0) await drain();
  late = { ...deferred(), taken: false };
  // the first drawing reads now and is answered last
  pg.root.getElementById("dialog").children[0].onclick();
  await drain();
  assert.equal(late.taken, true, "a drawing waits for its rows");
  st.add("user", "[from timer · msg 1] go on", "timer");
  // the socket came back: what was asked before may never be answered, and is not waited for
  pg.reconnect();
  await drain();
  assert.deepEqual(bubbles(pg.root), ["hello", "go on"]);
  late.resolve();
  await drain();
  assert.deepEqual(bubbles(pg.root), ["hello", "go on"], "the older read took nothing away");
  v.unmount();
});

test("the stored rows are read and drawn one time at once, with one more after it however often it was asked for (#1520)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  let held = null;
  const v = pg.mount((p) => {
    if (held === null || p["type"] !== "history") return st.answer(p);
    const was = st.answer(p), mine = deferred();
    held.push(mine);
    return mine.promise.then(() => was);
  });
  await drain();
  while (pg.t.fire() > 0) await drain();
  held = [];
  for (let i = 0; i < 5; i++) {
    st.add("user", `[from timer · msg ${i}] go ${i}`, "timer");
    pg.emit({ source: "lead", type: "send" });
    while (pg.t.fire() > 0) await drain();
  }
  assert.equal(held.length, 1, "one read is out");
  held[0].resolve();
  await drain();
  assert.equal(held.length, 2, "one more after it");
  held[1].resolve();
  await drain();
  while (pg.t.fire() > 0) await drain();
  assert.equal(held.length, 2);
  assert.deepEqual(bubbles(pg.root), ["hello", "go 0", "go 1", "go 2", "go 3", "go 4"]);
  v.unmount();
});

// #1327: a pass another client woke streams here as this page's own does
test("another client's pass streams its words and thoughts live, then comes from its stored row, once", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const ev = (p) => pg.emit({ source: "lead", client_id: "timer", ...p });
  const fire = async () => {
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  st.add("user", "[from timer · msg 1] go on", "timer");
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  await fire();
  ev({ type: "status", phase: "streaming", detail: { send_id: "a" } });
  ev({ type: "part_start", kind: "text", stream_id: "s1" });
  ev({ type: "part_delta", stream_id: "s1", text: "on my" });
  assert.deepEqual(bubbles(pg.root), ["go on", "on my"]);
  ev({ type: "part_delta", stream_id: "s1", text: " way" });
  assert.deepEqual(bubbles(pg.root), ["go on", "on my way"]);
  assert.equal(pg.kept.get("lead").inflight, null, "it is not this page's call");
  ev({ type: "part_end", stream_id: "s1" });
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok" } });
  st.add("assistant", "on my way");
  await fire();
  assert.deepEqual(bubbles(pg.root), ["go on", "on my way"], "drawn once");
  v.unmount();
});

// #1327: a pass that broke or was stopped after its first words says so from its stored row, whoever
// woke it: no event comes after its end
test("a pass that ends badly after its first words shows its stored error or stop row, another client's and this page's own", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const fire = async () => {
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  const seen = [];
  const add = (role, head, kind) => {
    st.add(role, head, "lead");
    if (kind) st.rows[st.rows.length - 1].kind = kind;
    if (role === "assistant" || kind) seen.push(head);
  };
  for (const [n, client_id] of [["1", "timer"], ["2", me]]) {
    const ev = (p) => pg.emit({ source: "lead", client_id, ...p });
    const half = async (id) => {
      ev({ type: "status", phase: "thinking", detail: { send_id: id } });
      await fire();
      ev({ type: "status", phase: "streaming", detail: { send_id: id } });
      ev({ type: "part_start", kind: "text", stream_id: id });
      ev({ type: "part_delta", stream_id: id, text: "half " + id });
      assert.ok(bubbles(pg.root).some((t) => t.includes("half " + id)));
      ev({ type: "part_abort", stream_id: id, reason: "aborted" });
    };
    // a failure is told, then its row is stored
    await half("f" + n);
    ev({ type: "status", phase: "failed", detail: { send_id: "f" + n, reason: "error" } });
    add("user", "the pass failed: boom " + n, "error");
    await fire();
    assert.deepEqual(bubbles(pg.root), seen, "the failed pass of " + client_id);
    // a stop stores its rows, then is told; a read between the two has them already
    await half("s" + n);
    add("assistant", "cut words " + n);
    add("user", "stopped by ann " + n, "stopped");
    ev({ type: "done" });
    await fire();
    ev({ type: "status", phase: "done", detail: { send_id: "s" + n, reason: "cancelled" } });
    await fire();
    assert.deepEqual(bubbles(pg.root), seen, "the stopped pass of " + client_id);
  }
  v.unmount();
});

// #1327: the event carries the running pass's `send_id` and the other agent's `client_id`
test("another agent's refused reply leaves the answer this page's own pass is streaming on the screen", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  while (pg.t.fire() > 0) await drain();
  ev({ type: "status", phase: "streaming", detail: { send_id: "a" } });
  ev({ type: "part_start", kind: "text", stream_id: "a" });
  ev({ type: "part_delta", stream_id: "a", text: "one " });
  ev({ client_id: "worker", type: "status", phase: "failed", detail: { send_id: "a", reason: "error", error: "no" } });
  st.add("user", "[reply to 2 · files read] contents", "lead");
  while (pg.t.fire() > 0) await drain();
  await drain();
  ev({ type: "part_delta", stream_id: "a", text: "two" });
  assert.ok(bubbles(pg.root).some((t) => t.includes("one two")), bubbles(pg.root).join(" | "));
  v.unmount();
});

// #1327: the end of the pass was in the gap: its stored answer takes the live copy's place
test("a reconnect after the answer ended drops the half-written live copy; one while it still runs keeps it", async () => {
  const pg = page();
  const st = store();
  let current = null;
  const v = pg.mount((p) => (p["type"] === "status" ? { current } : st.answer(p)));
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });
  const back = async () => {
    pg.reconnect();
    await drain();
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  st.add("user", "hi");
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  ev({ type: "status", phase: "streaming", detail: { send_id: "a" } });
  ev({ type: "part_start", kind: "text", stream_id: "s1" });
  ev({ type: "part_delta", stream_id: "s1", text: "the ans" });
  current = { phase: "streaming", send_id: "a", is_mine: true };
  await back();
  assert.deepEqual(bubbles(pg.root), ["hi", "the ans"], "it still runs");
  // the answer is stored and the next pass runs already
  st.add("assistant", "the answer");
  current = { phase: "thinking", send_id: "b", is_mine: true };
  await back();
  assert.deepEqual(bubbles(pg.root), ["hi", "the answer"]);
  v.unmount();
});

// #1327: a refusal is the view's own line, in no stored row
test("a refusal stays on the screen over a redraw, until the person sends again", async () => {
  const pg = page();
  const st = store();
  let refuse = true;
  const v = pg.mount((p) => (p["type"] === "send" && refuse ? { error: "no line", reason: "not_allowed" } : st.answer(p)));
  await drain();
  const say = async (t) => {
    pg.root.getElementById("text").value = t;
    pg.root.getElementById("send").onclick();
    await drain();
  };
  const redraw = async (head) => {
    st.add("user", head, "planner");
    pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "a" } });
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  const notices = () => pg.root.getElementById("dialog").querySelectorAll(".notice").map((n) => n.textContent);
  await say("an order");
  await redraw("one");
  assert.ok(bubbles(pg.root).includes("one"), "drawn again");
  assert.deepEqual(notices(), ["✕ no line"]);
  refuse = false;
  await say("an order");
  await redraw("two");
  assert.deepEqual(notices(), [], "sent again: the old refusal goes");
  v.unmount();
});

// #1327: the kernel's `retrying {attempt, of, kind}` in the live status row, whoever woke the pass
test("a retry says what it repeats and its count, until the next attempt writes", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const row = pg.root.getElementById("livestatus"), badge = pg.root.getElementById("badge");
  for (const client_id of ["web_other", me]) {
    const say = (phase, detail = {}) => pg.emit({ type: "status", source: "lead", client_id, phase, detail: { send_id: "a", ...detail } });
    say("streaming");
    say("retrying", { attempt: 1, of: 2, error: "line 1", kind: "call" });
    assert.equal(row.textContent, "malformed, retry 1 of 2", client_id);
    assert.deepEqual([badge.dataset["state"], badge.hidden, badge.textContent], ["working", false, ""], "at work: the border of its picture (#1523)");
    say("streaming");
    assert.equal(row.textContent, "writing…");
    say("retrying", { attempt: 2, of: 5, error: "the link broke" });
    assert.equal(row.textContent, "retry 2 of 5");
    say("done", { reason: "ok" });
    while (pg.t.fire() > 0) await drain();
    assert.equal(row.hidden, true);
    assert.deepEqual([badge.dataset["state"], badge.hidden], ["done", true], "done: no sign (#1523)");
  }
  v.unmount();
});

// #1327: an agent that is nearly always working is read back as any other
test("the earlier control pages back while a call runs, and keeps what streams", async () => {
  const pg = page();
  const st = store();
  for (let i = 1; i <= 320; i++) st.add("user", `m${i}`);
  const v = pg.mount((p) => {
    if (p["type"] !== "history" || p["after"] !== undefined) return st.answer(p);
    const older = st.rows.filter((r) => p["before"] === undefined || r.id < p["before"]);
    return { rows: older.slice(-p["limit"]), next: older.length > p["limit"] ? older[older.length - p["limit"]].id : null, total: st.rows.length };
  });
  await drain();
  const earlier = pg.root.getElementById("earlier");
  assert.equal(earlier.textContent, "Earlier: 20 messages");
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "streaming", detail: { send_id: "a" } });
  pg.emit({ type: "part_start", source: "lead", client_id: "web_other", kind: "text", stream_id: "s1" });
  pg.emit({ type: "part_delta", source: "lead", client_id: "web_other", stream_id: "s1", text: "at it" });
  earlier.onclick();
  await drain();
  const got = bubbles(pg.root);
  assert.deepEqual([got[0], got.length, got.at(-1)], ["m1", 321, "at it"]);
  assert.equal(earlier.hidden, true);
  v.unmount();
});

test("a finished job's long result is cut as a tool's text is, with the same button", async () => {
  const pg = page();
  const st = store();
  st.add("user", `[exec job 7 ended] ${JSON.stringify({ job_id: 7, output: Array.from({ length: 200 }, (_, i) => `line ${i}`) })}`);
  const v = pg.mount(st.answer);
  await drain();
  const who = pg.root.getElementById("dialog").querySelector(".who.muted"), more = who.querySelector(".more");
  assert.equal(bubbles(pg.root)[0].split("\n").length, 20);
  assert.match(more.textContent, /^show \d+ more lines$/);
  more.onclick();
  assert.ok(bubbles(pg.root)[0].includes("line 199"));
  v.unmount();
});

// #1327: the watch hands the page a copy of each call to the agent
test("a message another agent sends is drawn while a long request runs, not when the next one starts", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "streaming", detail: { send_id: "a" } });
  while (pg.t.fire() > 0) await drain();
  for (const type of ["send", "inquiry"]) {
    pg.emit({ type, text: `a ${type}` });
    st.add("user", `[from planner · msg 4]\na ${type}`, "planner");
    while (pg.t.fire() > 0) await drain();
    await drain();
    assert.equal(bubbles(pg.root).at(-1), `a ${type}`);
  }
  v.unmount();
});

// #1354: a message no call has read yet stands below the answer still being written, as a ghost
/** a chat whose call began at 100 s and writes `text`; `say(text, ts)` stores the person's message and tells of it */
async function writing(text) {
  const pg = page();
  const st = store();
  st.add("user", "tell me a story", "web");
  st.rows[0].attributes.ts = 99;
  const stops = [];
  const said = { stopped: true };
  const running = { current: null };
  const v = pg.mount((p) => {
    if (p["type"] === "stop") {
      stops.push(p);
      return { ...said };
    }
    return p["type"] === "status" ? running : st.answer(p);
  });
  await drain();
  const settle = async () => {
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  const pass = (phase, at, detail = {}) => {
    running.current = phase === "done" ? null : { phase, is_mine: false, send_id: `s${at}`, started_at: at };
    pg.emit({ type: "status", source: "lead", client_id: "web_other", phase, detail: { send_id: `s${at}`, started_at: at, ...detail } });
  };
  const part = (id, words) => {
    pg.emit({ type: "part_start", source: "lead", client_id: "web_other", stream_id: id, kind: "text" });
    pg.emit({ type: "part_delta", source: "lead", client_id: "web_other", stream_id: id, text: words });
  };
  pass("thinking", 100);
  await settle();
  part("p1", text);
  const say = async (words, ts) => {
    st.add("user", words, "web");
    st.rows.at(-1).attributes.ts = ts;
    pg.emit({ type: "send" });
    await settle();
  };
  const ghosts = () => pg.root.getElementById("dialog").querySelectorAll(".ghost").map((g) => g.querySelector(".msg").textContent);
  return { pg, st, v, stops, said, settle, pass, part, say, ghosts };
}

test("messages sent while an answer is written stand below it as ghosts, in order, and become messages where they stand (#1354)", async () => {
  const c = await writing("once upon");
  await c.say("shorter please", 101);
  await c.say("and in French", 102);
  assert.deepEqual(bubbles(c.pg.root), ["tell me a story", "once upon", "shorter please", "and in French"]);
  assert.deepEqual(c.ghosts(), ["shorter please", "and in French"]);
  const nodes = c.pg.root.getElementById("dialog").querySelectorAll(".ghost");
  assert.equal(nodes[0].querySelectorAll("button").length, 1, "each has its Send now");
  // what the answer adds goes above them
  c.part("p2", "a time");
  assert.deepEqual(bubbles(c.pg.root), ["tell me a story", "once upon", "a time", "shorter please", "and in French"]);
  // the answer ends and is stored; the next call reads both
  c.st.rows.splice(1, 0, { id: 9, parent: 1, role: "assistant", head: "once upon a time", kind: "assistant", attributes: { ts: 103 } });
  c.pass("done", 100, { reason: "ok" });
  c.pass("thinking", 104);
  assert.deepEqual(c.ghosts(), [], "read: no ghost any more");
  await c.settle();
  assert.deepEqual(bubbles(c.pg.root), ["tell me a story", "once upon a time", "shorter please", "and in French"], "each once, in its place");
  const dialog = c.pg.root.getElementById("dialog");
  assert.ok(nodes.every((n) => dialog.contains(n)), "the same nodes: nothing was drawn anew");
  assert.ok(!dialog.textContent.includes("waiting to be read"));
  c.v.unmount();
});

test("Send now on a ghost stops the answer being written, once, naming the part it writes (#1354)", async () => {
  const c = await writing("once upon");
  await c.say("shorter please", 101);
  const press = () => c.pg.root.getElementById("dialog").querySelector(".ghost").querySelector("button").onclick();
  press();
  press();
  await drain();
  assert.deepEqual(c.stops, [{ type: "stop", stream_id: "p1" }], "one stop, no second send");
  c.v.unmount();
});

test("Send now is pressed again on the part the answer writes by then; a refused stop says why (#1354)", async () => {
  const c = await writing("once upon");
  await c.say("shorter please", 101);
  c.said.stopped = false;
  const button = c.pg.root.getElementById("dialog").querySelector(".ghost").querySelector("button");
  button.onclick();
  c.pg.emit({ type: "part_end", source: "lead", client_id: "web_other", stream_id: "p1", ok: true });
  c.part("p2", "a time");
  delete c.said.stopped;
  c.said.error = "no line";
  await drain();
  assert.deepEqual(c.stops.map((s) => s.stream_id), ["p1", "p2"]);
  assert.ok(dialogText(c.pg.root).includes("✕ no line"));
  c.v.unmount();
});

test("a chat opened while an answer is written shows the message that waits (#1354)", async () => {
  const pg = page();
  const st = store();
  st.add("user", "tell me a story", "web");
  st.add("user", "shorter please", "web");
  st.rows[0].attributes.ts = 99;
  st.rows[1].attributes.ts = 101;
  const v = pg.mount((p) => (p["type"] === "status" ? { current: { phase: "streaming", is_mine: true, send_id: "s", started_at: 100, text_so_far: "once upon" } } : st.answer(p)));
  await drain();
  assert.deepEqual(bubbles(pg.root), ["tell me a story", "once upon", "shorter please"]);
  assert.equal(pg.root.getElementById("dialog").querySelectorAll(".ghost").length, 1);
  v.unmount();
});

// ─── the files an answer names (#1374) ─────────────────────────────────────

/** The page's file list as a fake `ctx.page.stat` (the files and folders of `there`, under `/work`) and `ctx.page.open`. */
function fileList(there) {
  const asked = [];
  const opened = [];
  const rel = (p) => (p.startsWith("/work/") ? p.slice(6) : p.startsWith("/") ? null : p.replace(/^\.\//, ""));
  return {
    asked,
    opened,
    services: {
      stat: async (paths) => {
        asked.push(paths);
        return paths.map((p) => {
          const r = rel(p);
          return r !== null && r in there ? { path: r, size: 10, dir: there[r] === "dir", picture: there[r] === "picture" } : null;
        });
      },
      open: (t) => void opened.push(t),
    },
  };
}
const openButtons = (root) => root.getElementById("dialog").querySelectorAll('[data-part="file-open"]').map((b) => [b.textContent, b.dataset["path"]]);
const filesCard = (root) => root.getElementById("dialog").querySelector('[data-part="files-card"]');

test("a finished answer gets an Open button at each path the page's file list names, and a card of its files; a click opens through the page", async () => {
  const pg = page();
  const st = store();
  const fl = fileList({ "plots/loss.png": "file", "plots/acc.png": "file", out: "dir", "src/run.py": "file" });
  st.add("user", "what did you make? /work/plots/loss.png");
  st.add("assistant", "Done: /work/plots/loss.png, `plots/acc.png` and /work/plots/missing.png, in the folder /work/out too. Again /work/plots/loss.png.\n\n```\nTraceback: /work/src/run.py:42\n```\n\nNot /tmp/x/y.png.");
  pg.mount(st.answer, undefined, fl.services);
  await drain();
  // one ask for the answer, each written path once; the person's own message asked nothing
  assert.deepEqual(fl.asked, [["/work/plots/loss.png", "plots/acc.png", "/work/plots/missing.png", "/work/out", "/work/src/run.py", "/tmp/x/y.png"]]);
  assert.deepEqual(openButtons(pg.root), [
    ["Open", "plots/loss.png"],
    ["Open", "plots/acc.png"],
    ["Open", "out"],
    ["Open", "plots/loss.png"],
    ["Open: run.py:42", "src/run.py"],
  ]);
  // the card: the files named, each once, in the order of the text; the folder is none of them
  const card = filesCard(pg.root);
  assert.equal(card.children[0].textContent, "Files");
  const names = card.querySelectorAll('[data-part="files-file"]');
  assert.deepEqual(names.map((b) => [b.textContent, b.title]), [["loss.png", "plots/loss.png"], ["acc.png", "plots/acc.png"], ["run.py", "src/run.py"]]);
  const among = ["plots/loss.png", "plots/acc.png", "src/run.py"];
  const buttons = pg.root.getElementById("dialog").querySelectorAll('[data-part="file-open"]');
  buttons[1].onclick();
  buttons[2].onclick();
  names[2].onclick();
  assert.deepEqual(fl.opened, [{ path: "plots/acc.png", among }, { path: "out", dir: true }, { path: "src/run.py", among, line: 42 }]);
  // the path's own button takes its line too
  buttons[4].onclick();
  assert.deepEqual(fl.opened.at(-1), { path: "src/run.py", among, line: 42 });
  // the words stay as they were written
  assert.ok(bubbles(pg.root)[0] === "what did you make? /work/plots/loss.png");
});

test("a path written with a line opens at that line, each button at its own; the card opens a file at the first line named for it", async () => {
  const pg = page();
  const st = store();
  const fl = fileList({ "src/run.py": "file", "src/lib.py": "file", out: "dir" });
  st.add("assistant", "See /work/src/run.py, `src/run.py:7` and src/run.py:90:3; src/lib.py has none; the folder is /work/out:5.");
  pg.mount(st.answer, undefined, fl.services);
  await drain();
  const among = ["src/run.py", "src/lib.py"];
  for (const b of pg.root.getElementById("dialog").querySelectorAll('[data-part="file-open"]')) b.onclick();
  const by = (p, dir) => fl.opened.filter((t) => t.path === p && (t.dir === true) === dir);
  assert.deepEqual(by("src/run.py", false).map((t) => t.line).sort(), [7, 90, undefined]);
  assert.ok(fl.opened.some((t) => t.path === "src/run.py" && !("line" in t)), "written with no line: none is passed");
  assert.deepEqual(by("src/lib.py", false), [{ path: "src/lib.py", among }]);
  assert.deepEqual(by("out", true), [{ path: "out", dir: true }], "a folder has no line");
  fl.opened.length = 0;
  for (const b of filesCard(pg.root).querySelectorAll('[data-part="files-file"]')) b.onclick();
  assert.deepEqual(fl.opened, [{ path: "src/run.py", among, line: 7 }, { path: "src/lib.py", among }]);
});

test("the card is read back from the stored rows alone: the same rows drawn by a new view give the same card; one file gives none", async () => {
  const pg = page();
  const st = store();
  const fl = fileList({ "a.md": "file", "b/c.txt": "file" });
  st.add("assistant", "See ./a.md and b/c.txt and ./a.md again.");
  st.add("assistant", "Only ./a.md here.");
  const first = pg.mount(st.answer, undefined, fl.services);
  await drain();
  const card = (root) => root.getElementById("dialog").querySelectorAll('[data-part="files-file"]').map((b) => b.dataset["path"]);
  assert.deepEqual(card(pg.root), ["a.md", "b/c.txt"]);
  assert.equal(pg.root.getElementById("dialog").querySelectorAll('[data-part="files-card"]').length, 1, "the answer with one file has no card");
  first.unmount();
  pg.mount(st.answer, undefined, fl.services);
  await drain();
  assert.deepEqual(card(pg.root), ["a.md", "b/c.txt"]);
  assert.deepEqual(openButtons(pg.root).map((b) => b[1]), ["a.md", "b/c.txt", "a.md", "a.md"]);
});

test("an answer being written is asked nothing; the stored row that takes its place is", async () => {
  const pg = page();
  const st = store();
  const fl = fileList({ "plots/a.png": "file" });
  pg.mount(st.answer, undefined, fl.services);
  await drain();
  const me = String(pg.calls.find((c) => c["type"] === "status")?.["client_id"]);
  const ev = (p) => pg.emit({ source: "lead", client_id: me, ...p });
  st.add("user", "plot it");
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  ev({ type: "part_start", kind: "text", stream_id: "a1" });
  ev({ type: "part_delta", stream_id: "a1", text: "The plot is /work/plots/a.png" });
  await drain();
  assert.ok(dialogText(pg.root).includes("/work/plots/a.png"), "the words are drawn as they come");
  assert.deepEqual([fl.asked, openButtons(pg.root)], [[], []]);
  ev({ type: "part_end", stream_id: "a1" });
  st.add("assistant", "The plot is /work/plots/a.png");
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok" } });
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.deepEqual(fl.asked, [["/work/plots/a.png"]]);
  assert.deepEqual(openButtons(pg.root), [["Open", "plots/a.png"]]);
});

test("a page with no file list, a message of another agent and a tool's output get no button", async () => {
  const pg = page();
  const st = store();
  st.add("assistant", "The plot is /work/plots/a.png");
  st.add("user", "[from planner · msg 4] see /work/plots/a.png", "planner");
  // no `stat` on the page (an older page): plain text
  pg.mount(st.answer);
  await drain();
  assert.deepEqual(openButtons(pg.root), []);
  // with a list: only the agent's own answer is asked
  const fl = fileList({ "plots/a.png": "file" });
  pg.mount(st.answer, undefined, fl.services);
  await drain();
  assert.deepEqual(fl.asked, [["/work/plots/a.png"]]);
  assert.equal(openButtons(pg.root).length, 1);
});

test("a reconnect asks the page's file list again", async () => {
  const pg = page();
  const st = store();
  const fl = fileList({ "plots/a.png": "file" });
  st.add("assistant", "The plot is /work/plots/a.png");
  pg.mount(st.answer, undefined, fl.services);
  await drain();
  assert.equal(fl.asked.length, 1);
  st.add("assistant", "Again /work/plots/a.png");
  pg.reconnect();
  while (pg.t.fire() > 0) await drain();
  await drain();
  assert.equal(fl.asked.length, 2, "the new answer asked again, the kept answer of before the reconnect was dropped");
});

/** The page's pictures as a fake `ctx.page.picture`: what was read, and what was freed. */
function pictures(refuse = []) {
  const read = [];
  const freed = [];
  return { read, freed, picture: async (path) => (read.push(path), refuse.includes(path) ? null : { url: `blob:${path}`, free: () => void freed.push(path) }) };
}
const thumbs = (root) => root.getElementById("dialog").querySelectorAll('[data-part="files-thumb"]').map((i) => [i.src, i.alt]);
const cardNames = (root) => root.getElementById("dialog").querySelectorAll('[data-part="files-file"]').map((b) => b.textContent);

test("the card shows a picture file as a small picture only while the card is in view; out of view the picture goes and its bytes are freed", async () => {
  const pg = page();
  const st = store();
  const fl = fileList({ "plots/loss.png": "picture", "plots/acc.png": "picture", "notes.md": "file" });
  const pics = pictures(["plots/acc.png"]);
  st.add("assistant", "Made plots/loss.png, plots/acc.png and ./notes.md.");
  const view = pg.mount(st.answer, undefined, { ...fl.services, picture: pics.picture });
  await drain();
  // the card is drawn with names: nothing is read before it is in view
  assert.deepEqual([cardNames(pg.root), pics.read], [["loss.png", "acc.png", "notes.md"], []]);
  pg.inView(true);
  await drain();
  // the pictures were asked for, never the other file; the one that could not be read keeps its name
  assert.deepEqual(pics.read, ["plots/loss.png", "plots/acc.png"]);
  assert.deepEqual(thumbs(pg.root), [["blob:plots/loss.png", "loss.png"]]);
  assert.deepEqual(cardNames(pg.root), ["", "acc.png", "notes.md"]);
  // seen again while in view: nothing is read twice
  pg.inView(true);
  await drain();
  assert.equal(pics.read.length, 2);
  // the card leaves: the name again, the bytes freed
  pg.inView(false);
  assert.deepEqual([thumbs(pg.root), cardNames(pg.root), pics.freed], [[], ["loss.png", "acc.png", "notes.md"], ["plots/loss.png"]]);
  // back in view it is read again; the view unmounted frees it and watches no more
  pg.inView(true);
  await drain();
  assert.equal(thumbs(pg.root).length, 1);
  view.unmount();
  assert.deepEqual([pics.freed, pg.viewed.size], [["plots/loss.png", "plots/loss.png"], 0]);
});

test("a picture that arrives after its card left is freed and not drawn; a card shows at most 8 pictures, the rest by name", async () => {
  const pg = page();
  const st = store();
  const names = Array.from({ length: 10 }, (_, i) => `p/${i}.png`);
  const fl = fileList(Object.fromEntries(names.map((n) => [n, "picture"])));
  const pics = pictures();
  st.add("assistant", `Plots: ${names.join(" ")}`);
  pg.mount(st.answer, undefined, { ...fl.services, picture: pics.picture });
  await drain();
  pg.inView(true);
  pg.inView(false);
  await drain();
  assert.deepEqual(pics.read, names.slice(0, 8), "the ninth and tenth are never read");
  assert.deepEqual([thumbs(pg.root), pics.freed], [[], names.slice(0, 8)]);
  pg.inView(true);
  await drain();
  assert.equal(thumbs(pg.root).length, 8);
  assert.deepEqual(cardNames(pg.root).slice(8), ["8.png", "9.png"]);
});

test("a page with no picture service shows the card's pictures by name", async () => {
  const pg = page();
  const st = store();
  const fl = fileList({ "a.png": "picture", "b.png": "picture" });
  st.add("assistant", "See ./a.png and ./b.png");
  pg.mount(st.answer, undefined, fl.services);
  await drain();
  pg.inView(true);
  await drain();
  assert.deepEqual([thumbs(pg.root), cardNames(pg.root)], [[], ["a.png", "b.png"]]);
});

// BACK TO A MESSAGE (#1355)
// a chat of two exchanges that folds as the chat would; `refuse`: its answer to every `context_fold`
function rewindable(refuse) {
  const pg = page();
  const st = store();
  ["first question", "first answer", "wrong question", "wrong answer"].forEach((t, i) => st.add(i % 2 ? "assistant" : "user", t, i % 2 ? undefined : "web"));
  // the chat's whole rows (`rows`): the folds and the views stored with them
  const whole = [];
  const folds = [];
  // what a `status` read says runs
  const runs = { current: null };
  const answer = (p) => {
    if (p["type"] === "status") return runs;
    if (p["type"] === "rows") return { rows: whole, next: null };
    if (p["type"] === "history" && typeof p["fold"] === "number") {
      const f = whole.find((r) => r.id === p["fold"]);
      return { rows: st.rows.filter((r) => f.refs.includes(r.id)), next: null };
    }
    if (p["type"] === "context_fold") {
      folds.push(p);
      if (refuse) return refuse;
      const at = st.rows.findIndex((r) => r.id === p["from"]);
      if (at < 0) return { error: "context_fold: bad argument `from`", reason: "bad_arg", arg: "from" };
      const id = st.rows.length + 1, refs = st.rows.slice(at).map((r) => r.id);
      whole.push({ id, role: "user", kind: "fold", refs, body: p["summary"] }, { kind: "view", why: "context_fold", ids: st.rows.slice(0, at).map((r) => ({ id: r.id })).concat([{ id }]) });
      st.rows.push({ id, role: "user", kind: "fold", head: "[fold " + id + "] " + p["summary"] });
      return { folded: id, rows: refs.length, summarized: true };
    }
    return st.answer(p);
  };
  const v = pg.mount(answer);
  const dialog = () => pg.root.getElementById("dialog");
  const part = (name) => dialog().querySelectorAll('[data-part="' + name + '"]');
  // "back to here" under the message that says `text`
  const back = (text) => dialog().querySelectorAll(".who").find((w) => w.querySelector(".msg").textContent === text).querySelector('[data-part="rewind"]');
  // the messages of the transcript itself, without the ones a line shows
  const top = () => dialog().children.filter((n) => n.classList.contains("who")).map((w) => w.querySelector(".msg").textContent);
  return { pg, st, v, whole, folds, runs, part, back, top };
}

test("back to here: asked first; then one context_fold from the row after the message, and one line stands for the rows set aside (#1355)", async () => {
  const c = rewindable();
  await drain();
  assert.equal(c.part("rewind").length, 4, "every stored message offers it");
  c.back("first answer").onclick();
  assert.equal(c.part("rewind-ask").length, 1);
  assert.ok(c.part("rewind-ask")[0].textContent.includes(chatState.REWIND_ASK));
  // cancelled: nothing is sent
  c.part("rewind-no")[0].onclick();
  assert.equal(c.part("rewind-ask").length, 0);
  assert.equal(c.folds.length, 0);
  c.back("first answer").onclick();
  c.part("rewind-yes")[0].onclick();
  await drain();
  assert.deepEqual(c.folds, [{ type: "context_fold", from: 3, summary: chatState.REWIND_TEXT }]);
  assert.equal(c.pg.calls.filter((p) => p["type"] === "stop").length, 0, "no answer ran: nothing to stop");
  assert.deepEqual(bubbles(c.pg.root), ["first question", "first answer"], "the rows after the message left the transcript");
  assert.equal(c.part("rewind").length, 2);
  const line = c.part("aside-line");
  assert.deepEqual(line.map((l) => l.textContent), ["2 rows set aside · show"]);
  assert.equal(c.part("aside-rows")[0].hidden, true);
  // a press reads what was set aside from the chat and shows it; none of it offers a way back
  line[0].onclick();
  await drain();
  assert.deepEqual(c.pg.calls.filter((p) => p["type"] === "history" && p["fold"] !== undefined), [{ type: "history", fold: 5 }]);
  assert.equal(line[0].textContent, "2 rows set aside · hide");
  assert.equal(c.part("aside-rows")[0].hidden, false);
  assert.deepEqual(c.part("aside-rows")[0].querySelectorAll(".msg").map((m) => m.textContent), ["wrong question", "wrong answer"]);
  assert.equal(c.part("aside-rows")[0].querySelectorAll('[data-part="rewind"]').length, 0);
  line[0].onclick();
  assert.equal(c.part("aside-rows")[0].hidden, true);
  // the next exchange stands under the line
  c.st.add("user", "right question", "web");
  c.pg.reconnect();
  await drain();
  assert.deepEqual(c.top(), ["first question", "first answer", "right question"]);
  assert.equal(c.part("aside").length, 1);
  c.v.unmount();
});

test("back to here while an answer is written stops it first; a refusal is shown and nothing is set aside (#1355)", async () => {
  const c = rewindable();
  await drain();
  c.runs.current = { phase: "thinking", send_id: "s", started_at: 5 };
  c.pg.emit({ type: "status", phase: "thinking", source: "lead", client_id: "web_other", detail: { send_id: "s", started_at: 5 } });
  await drain();
  c.back("first question").onclick();
  c.part("rewind-yes")[0].onclick();
  await drain();
  const sent = c.pg.calls.filter((p) => p["type"] === "stop" || p["type"] === "context_fold").map((p) => p["type"]);
  assert.deepEqual(sent, ["stop", "context_fold"], "the stop goes first");
  assert.equal(c.folds[0].from, 2);
  c.v.unmount();

  const r = rewindable({ error: "context_fold: a pass is running for lead", reason: "busy" });
  await drain();
  r.back("first answer").onclick();
  r.part("rewind-yes")[0].onclick();
  await drain();
  assert.equal(r.folds.length, 1);
  assert.ok(dialogText(r.pg.root).includes("✕ context_fold: a pass is running for lead"));
  assert.equal(bubbles(r.pg.root).length, 4, "every row stays drawn");
  assert.equal(r.part("aside").length, 0);
  r.v.unmount();
});

test("a message the model reads only inside a summary is refused on the page, with the nearest that work; a summary is drawn as before (#1355)", async () => {
  const c = rewindable();
  // a pass folded the first three rows by itself, with the very words a rewind writes
  c.whole.push({ id: 5, role: "user", kind: "fold", refs: [1, 2, 3], body: chatState.REWIND_TEXT }, { kind: "view", why: "fold", ids: [{ id: 5 }, { id: 4 }] });
  c.st.rows.push({ id: 5, role: "user", kind: "fold", head: "[fold 5] " + chatState.REWIND_TEXT });
  await drain();
  c.pg.emit({ type: "status", phase: "done", source: "lead", detail: { send_id: "s", reason: "ok" } });
  while (c.pg.t.fire() > 0) await drain();
  assert.equal(c.part("aside").length, 0, "no rewind: who made the fold tells, not its words");
  assert.deepEqual(bubbles(c.pg.root).slice(0, 4), ["first question", "first answer", "wrong question", "wrong answer"], "its rows stay drawn");
  c.back("first answer").onclick();
  c.part("rewind-yes")[0].onclick();
  await drain();
  assert.equal(c.folds.length, 0, "nothing was sent");
  assert.ok(dialogText(c.pg.root).includes("✕ this message is inside a summary the model reads in its place (fold 5), so the conversation cannot go back to it. The nearest messages it can go back to: “wrong question”, the last one in it."), dialogText(c.pg.root));
  // the fold's last row is a point: the row after the fold
  c.back("wrong question").onclick();
  c.part("rewind-yes")[0].onclick();
  await drain();
  assert.deepEqual(c.folds.map((f) => f.from), [4]);
  c.v.unmount();
});

// #1312: the sender's picture is the one the page's agents list draws for that agent
test("every sender line has a picture: the page's list's for that agent, the placeholder for a sender it has no row for and on a page with no list; none comes and goes while the page does not know yet", async () => {
  const pg = page();
  const st = store();
  st.add("user", "[from planner · msg 4] the plan is ready", "planner");
  st.add("user", "[from stranger · msg 5] hello", "stranger");
  st.add("user", "typed here");
  // undefined: not known yet; null: no row; a string: the row's picture
  const faces = signal(undefined);
  const v = pg.mount(st.answer, undefined, { face: (id) => (faces.value === undefined ? undefined : faces.value[id] ?? null) });
  await drain();
  const of = (root) => [...root.getElementById("dialog").querySelectorAll('[data-part="sender-face"]')];
  const pics = (root) => of(root).map((p) => p.children.map((c) => c.className || c.tagName.toLowerCase()).join());
  assert.deepEqual(pics(pg.root), ["", ""], "not known yet: each sender line holds its picture's box, empty; a message with no sender line has none");
  assert.deepEqual(of(pg.root).map((p) => [p.hidden, p.attrs["aria-hidden"]]), [[false, "true"], [false, "true"]]);
  faces.value = { planner: '<i class="robot"></i>' };
  assert.deepEqual(pics(pg.root), ["robot", "svg"], "the known sender's picture; the placeholder for the one with no row");
  assert.match(dialogText(pg.root), /planner to /, "the name stays as it is");
  assert.deepEqual([...pg.root.getElementById("dialog").querySelectorAll('[data-part="sender"]')].map((s) => s.textContent.split(" to ")[0]), ["planner", "stranger"]);
  faces.value = undefined;
  assert.deepEqual(pics(pg.root), ["robot", "svg"], "the list drawn again: what is shown stays until it answers");
  faces.value = { stranger: '<i class="tool"></i>' };
  assert.deepEqual(pics(pg.root), ["svg", "tool"], "the list's answer changed: so do the pictures");
  v.unmount();
  // a page that cannot say (it has no list): the placeholder at once
  const bare = page();
  const w = bare.mount(st.answer);
  await drain();
  assert.deepEqual(pics(bare.root), ["svg", "svg"]);
  assert.match(dialogText(bare.root), /planner to /);
  w.unmount();
});

// WHAT MOVES IN THE CHAT: a node carries the class of its motion (`m-…`) from the moment it is made or changes; the
// browser takes it off when it has played. Here nothing plays, so a class stays: `moved` lists them and clears them

/** what moves now, as `part.class` in the order of the page; the classes are taken off, as after they played */
const moved = (root) =>
  root.all().flatMap((e) => {
    const on = e.className.split(" ").filter((c) => c.startsWith("m-"));
    for (const c of on) e.classList.remove(c);
    return on.map((c) => `${e.dataset.part ?? e.id ?? ""}.${c}`.replace(/^\./, e.querySelector?.(".msg")?.dataset.part ? `${e.querySelector(".msg").dataset.part}.` : "."));
  });
/** the rows of the conversation that move, with what they say */
const entering = (root) =>
  root.getElementById("dialog").children.filter((n) => n.dataset.part !== "live-status" && / m-/.test(` ${n.className}`)).map((n) => `${n.className.split(" ").filter((c) => c.startsWith("m-")).join(" ")}: ${(n.querySelector(".msg") ?? n).textContent}`);

test("nothing moves in the first drawing of a chat, when it is mounted again, when older messages are loaded, or after a reconnect", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  st.add("assistant", "hi there");
  const call = '{"name":"send","arguments":{"routing":{"target_id":"files"},"type":"read"}}';
  st.add("assistant", call);
  st.add("user", "[reply to 9 · files read · ↑3]\nthe file", "lead");
  const open = [{ re: 9, text: "which one?", kind: "text", ts: 1 }];
  let keep = 2;
  const answer = (p) => {
    if (p["type"] === "inquiries") return { inquiries: open };
    // a page of the newest rows, and how many are older
    if (p["type"] === "history" && !(p["after"] > 0)) return { rows: st.rows.slice(-keep), total: st.rows.length };
    return st.answer(p);
  };
  const settle = async () => {
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  const first = pg.mount(answer);
  await settle();
  assert.equal(pg.root.getElementById("dialog").querySelectorAll(".inq").length, 1);
  assert.deepEqual(moved(pg.root), [], "the first drawing, its question and its state among it");
  assert.deepEqual(bubbles(pg.root), [], "the calls alone");
  keep = 4;
  pg.root.getElementById("earlier").onclick();
  await settle();
  assert.deepEqual(bubbles(pg.root), ["hello", "hi there"], "the older ones are drawn");
  assert.deepEqual(moved(pg.root), [], "older messages come in without motion");
  // rows came while the socket was away
  keep = 7;
  st.add("user", "[from planner · msg 4] while you were away", "planner");
  st.add("assistant", call);
  st.add("user", "[reply to 10 · files read · ↑6]\nanother file", "lead");
  pg.reconnect();
  await settle();
  assert.ok(bubbles(pg.root).includes("while you were away"));
  assert.deepEqual(moved(pg.root), [], "what a reconnect reads is there at once");
  first.unmount();
  const second = pg.mount(answer);
  await settle();
  assert.deepEqual(moved(pg.root), [], "mounted again");
  // and from here on a new row moves
  keep = 8;
  st.add("user", "[from planner · msg 5] now", "planner");
  pg.emit({ type: "send" });
  await settle();
  assert.deepEqual(entering(pg.root), ["m-in: now"]);
  second.unmount();
});

test("a new last row comes in once; a redraw of the rows moves nothing", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  const v = pg.mount(st.answer);
  await drain();
  const read = async () => {
    pg.emit({ type: "send" });
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  st.add("user", "[from planner · msg 4] the plan", "planner");
  await read();
  assert.deepEqual(entering(pg.root), ["m-in: the plan"], "only the new one");
  moved(pg.root);
  await read();
  assert.deepEqual(entering(pg.root), [], "drawn again, it does not come in again");
  // the row says more by now (its cost was stored): it is made anew, and is the row the person sees
  st.rows[1].head += ", changed";
  await read();
  assert.ok(bubbles(pg.root).includes("the plan, changed"));
  assert.deepEqual(entering(pg.root), []);
  v.unmount();
});

test("an answer comes in when its first part does; the stored row that takes its place does not come in again, its calls do", async () => {
  const c = await writing("I will read it.");
  c.v.unmount();
  // `writing` mounts and streams at once: the same with a view that stood before
  const pg = page();
  const st = store();
  st.add("user", "read it");
  const v = pg.mount(st.answer);
  await drain();
  const ev = (p) => pg.emit({ source: "lead", client_id: "web_other", ...p });
  const settle = async () => {
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  await settle();
  moved(pg.root);
  ev({ type: "part_start", kind: "thinking", stream_id: "t" });
  ev({ type: "part_delta", stream_id: "t", text: "hm" });
  ev({ type: "part_end", stream_id: "t" });
  ev({ type: "part_start", kind: "text", stream_id: "a1" });
  ev({ type: "part_delta", stream_id: "a1", text: "I will read it." });
  assert.equal(entering(pg.root).length, 2, "the thought and the answer came in");
  const live = pg.root.getElementById("dialog").querySelector(".writes");
  assert.ok(live.classList.contains("live"), "it is being written");
  ev({ type: "part_end", stream_id: "a1" });
  assert.ok(!live.classList.contains("live"), "its last word is there: the sign goes");
  moved(pg.root);
  st.add("assistant", 'I will read it.\n{"name":"send","arguments":{"routing":{"target_id":"files"},"type":"read"}}');
  st.rows.at(-1).has_thinking = true;
  ev({ type: "status", phase: "done", detail: { send_id: "a", reason: "ok" } });
  await settle();
  assert.equal(pg.root.getElementById("dialog").querySelectorAll(".writes").length, 0, "the stored row took its place");
  assert.deepEqual(bubbles(pg.root), ["read it", "I will read it."]);
  assert.deepEqual(entering(pg.root).map((t) => t.slice(0, 17)), ["m-in: 1 tool call"], "only what was not on the screen");
  v.unmount();
});

test("a part whose pass ends with no end told of the part is not shown as being written for ever", async () => {
  const pg = page();
  const st = store();
  const v = pg.mount(st.answer);
  await drain();
  const ev = (p) => pg.emit({ source: "lead", client_id: "web_other", ...p });
  ev({ type: "status", phase: "thinking", detail: { send_id: "a" } });
  while (pg.t.fire() > 0) await drain();
  for (const kind of ["thinking", "text"]) {
    ev({ type: "part_start", kind, stream_id: kind });
    ev({ type: "part_delta", stream_id: kind, text: "hm" });
  }
  assert.equal(pg.root.getElementById("dialog").querySelectorAll(".live").length, 2);
  ev({ type: "status", phase: "idle", detail: { send_id: "a", reason: "ok" } });
  assert.equal(pg.root.getElementById("dialog").querySelectorAll(".live").length, 0);
  v.unmount();
});

test("my message comes up from the field once: other changes leave it, it stays until its row is drawn, and the row takes its place", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  let held = null;
  const v = pg.mount((p) => (p["type"] === "send" ? { accepted: true, re: 2 } : held !== null && p["type"] === "rows" ? held.promise.then(() => st.answer(p)) : st.answer(p)));
  await drain();
  pg.root.getElementById("text").value = "do it";
  pg.root.getElementById("send").onclick();
  const queue = pg.root.getElementById("queue");
  const mine = queue.children[0];
  assert.ok(mine.classList.contains("m-sent"));
  // a node put in again plays its motion again: a key typed leaves it where it is
  let puts = 0;
  const put = queue.appendChild, before = queue.insertBefore;
  queue.appendChild = (n) => (puts++, put.call(queue, n));
  queue.insertBefore = (n, ref) => (puts++, before.call(queue, n, ref));
  pg.root.getElementById("text").value = "a";
  pg.root.getElementById("text").fire("input");
  assert.equal(puts, 0, "the queued message was not put in again");
  await drain();
  st.add("user", "[from web_ws] do it", "web_ws"); // as the page's own agent sends it
  st.rows[1].bytes = 200; // its whole text is read too
  held = deferred();
  while (pg.t.fire() > 0) await drain();
  // its row is read, the drawing still waits for the rest: a state change meanwhile takes nothing away
  pg.emit({ type: "status", source: "lead", client_id: "web_other", phase: "thinking", detail: { send_id: "z" } });
  assert.equal(queue.textContent, "do it", "it is on the screen until its row is");
  held.resolve();
  await drain();
  while (pg.t.fire() > 0) await drain();
  assert.equal(queue.textContent, "");
  assert.deepEqual(entering(pg.root), ["m-solid: do it"], "it settles into its place, it does not come in again");
  v.unmount();
});

test("my message stays on the screen while a drawing that began before its row was stored is put on the page", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  let held = null;
  // the whole history, as a drawing reads it, answers with the rows of the moment it was asked, when it is let go
  const v = pg.mount((p) => {
    if (p["type"] === "send") return { accepted: true, re: 2 };
    if (held === null || p["type"] !== "history" || p["after"] > 0) return st.answer(p);
    const then = st.answer(p), mine = deferred();
    held.push(mine);
    return mine.promise.then(() => then);
  });
  await drain();
  pg.root.getElementById("text").value = "do it";
  pg.root.getElementById("send").onclick();
  await drain();
  const shown = () => pg.root.getElementById("queue").textContent + bubbles(pg.root).slice(1).join("");
  assert.equal(shown(), "do it");
  held = [];
  // a drawing begins: its rows do not hold the message yet
  pg.root.getElementById("dialog").children[0].onclick();
  await drain();
  assert.equal(held.length, 1, "a drawing is out");
  st.add("user", "[from web_ws] do it", "web_ws");
  while (pg.t.fire() > 0) await drain();
  assert.equal(held.length, 1, "the next one waits for its end (#1520)");
  held[0].resolve();
  held[0] = null;
  // (its rows are put on the page before the next read is answered)
  for (let i = 0; i < 20 && held.length < 2; i++) await Promise.resolve();
  assert.equal(shown(), "do it", "the older drawing does not hold it: it stays where it was");
  held.slice(1).forEach((h) => h.resolve());
  held = null;
  await drain();
  assert.equal(pg.root.getElementById("queue").textContent, "");
  assert.equal(shown(), "do it");
  v.unmount();
});

test("the setup button and /setup call the chat's setup; a chat that names no setup backend has no button", async () => {
  for (const names of ["setup", null]) {
    const pg = page();
    const st = store();
    const sent = [];
    const v = pg.mount(
      (p) => (sent.push(p), p["type"] === "setup" ? (names ? { setup: true, backend: names } : { error: "no setup backend" }) : st.answer(p)),
      () => ({ id: "lead", display_name: "Lead", provider_id: "p", setup_aibackend_id: names }),
    );
    await drain();
    const button = pg.root.getElementById("setup");
    assert.equal(button.hidden, names === null);
    const calls = () => sent.filter((p) => p["type"] === "setup").length;
    if (names) button.onclick();
    pg.root.getElementById("text").value = "/setup";
    pg.root.getElementById("send").onclick();
    await drain();
    assert.equal(calls(), names ? 2 : 1);
    assert.equal(sent.filter((p) => p["type"] === "send").length, 0, "it is no message");
    assert.equal(pg.root.getElementById("dialog").textContent.includes("no setup backend"), names === null);
    v.unmount();
  }
});

test("the chat's robot wears the skin its record names (ui.robot), and another once that changes", async () => {
  const pg = page();
  const st = store();
  const rf = { id: "lead", display_name: "Lead", provider_id: "p", parent_id: "home" };
  let changed;
  const v = pg.mount(st.answer, () => ({ ...rf }), { watch: (_, fn) => ((changed = fn), () => {}) });
  await drain();
  const robot = pg.root.getElementById("robot");
  assert.equal(robot.dataset.skin, "generic");
  for (const [ui, skin] of [[{ robot: "lead" }, "lead"], [{}, "generic"], [{ robot: "worker" }, "worker"], [null, "generic"]]) {
    rf.ui = ui;
    changed({ type: "agent_updated", id: "lead" });
    await drain();
    assert.equal(robot.dataset.skin, skin);
  }
  v.unmount();
});

test("a message whose row is gone by the drawing (the chat was cleared meanwhile) does not stay in the queue", async () => {
  const pg = page();
  const st = store();
  st.add("user", "hello");
  // its row is told of, and the history a drawing reads holds no row any more
  let cleared = false;
  const v = pg.mount((p) => (p["type"] === "send" ? { accepted: true, re: 2 } : cleared && p["type"] === "history" && !(p["after"] > 0) ? { rows: [] } : st.answer(p)));
  await drain();
  pg.root.getElementById("text").value = "do it";
  pg.root.getElementById("send").onclick();
  await drain();
  st.add("user", "[from web_ws] do it", "web_ws");
  cleared = true;
  while (pg.t.fire() > 0) await drain();
  assert.equal(pg.root.getElementById("queue").textContent, "");
  v.unmount();
});

test("a reply that lands is marked once, on the group's line while it is closed and on its row while it is open; a failed one is marked as failed; a new call slides into an open group", async () => {
  const pg = page();
  const st = store();
  const call = (verb) => `{"name":"send","arguments":{"routing":{"target_id":"files"},"type":"${verb}"}}`;
  st.add("user", "go");
  st.add("assistant", `${call("read")}\n${call("list")}`);
  const v = pg.mount(st.answer);
  await drain();
  const read = async () => {
    pg.emit({ type: "send" });
    while (pg.t.fire() > 0) await drain();
    await drain();
  };
  assert.deepEqual(moved(pg.root), []);
  const box = pg.root.getElementById("dialog").querySelector("details.tools"), sum = box.querySelector("summary");
  const marks = () => {
    const on = [["line", sum], ...box.querySelectorAll(".call").map((r, i) => [`call ${i}`, r])].filter(([, n]) => / m-/.test(` ${n.className}`)).map(([k, n]) => `${k}:${n.className.split(" ").find((c) => c.startsWith("m-"))}`);
    moved(pg.root);
    return on;
  };
  st.add("user", "[reply to 9 · files read · ↑2 · 1 of 2 in batch 2 · 1 still running]\nthe file", "lead");
  await read();
  assert.deepEqual(marks(), ["line:m-done"]);
  await read();
  assert.deepEqual(marks(), [], "marked once");
  st.rows[2].head += ", all of it";
  // (a stored row does not change: another store is read after a reconnect)
  pg.reconnect();
  await drain();
  assert.deepEqual(marks(), [], "a reply that was there and says more is no new one");
  openBox(box);
  assert.ok(box.textContent.includes("all of it"));
  assert.deepEqual(marks(), [], "a reply that was there and says more is no new one");
  st.add("user", '[reply to 10 · files list · ↑2 · 2 of 2 in batch 2]\n{"error":"no such folder","reason":"not_found"}', "lead");
  await read();
  assert.deepEqual(box.querySelectorAll("pre").map((n) => n.classList.contains("bad")), [false, false, false, true], "the failed reply alone has the colours of a failure (#1452)");
  assert.deepEqual(marks(), ["call 1:m-fail"]);
  st.add("assistant", call("stat"));
  await read();
  assert.deepEqual(marks(), ["call 2:m-in"]);
  v.unmount();
});

test("failedReply: an object with an error, whatever stands before it; a text or an answer that only speaks of errors is none", () => {
  const h = "[reply to 9 · files read · ↑2]";
  assert.equal(failedReply(`${h}\n{"error":"gone"}`), true);
  assert.equal(failedReply(`${h}\nYour call was wrong.\n{"you_sent":{},"error":"no verb"}`), true);
  assert.equal(failedReply(`${h}\n{"error":"cut sho`), true, "a digest cut short");
  assert.equal(failedReply(`${h}\n{"error":null,"content":"x"}`), false);
  assert.equal(failedReply(`${h}\n{"content":"{\\"error\\":1}"}`), false);
  assert.equal(failedReply(`${h}\nno error here`), false);
});

test("arrivals: what stands under the rows is no end of them; an answered question and a report take the place of what was there", () => {
  const s = (value) => signal(value);
  const a = { kind: "msg", role: "user", text: "a", meta: "" }, live = { kind: "msg", role: "assistant", meta: "", live: true };
  const open = { kind: "inquiry", state: s("open") }, answered = { kind: "inquiry", state: s("answered"), said: "yes" };
  const n = { kind: "msg", role: "user", text: "n", meta: "planner to me" }, mine = { kind: "msg", role: "user", text: "yes", meta: "web_ws to me", row: 7 };
  const old = { kind: "msg", role: "user", text: "old", meta: "" };
  const at = (list, was, gone = [], sent = [], redrawn = []) => list.map((e) => arrivals(list, (x) => was.includes(x), gone, new Set(redrawn), sent).get(e));
  assert.deepEqual(at([old, a, n, live, open], [a, live, open]), [undefined, undefined, "m-in", undefined, undefined], "above the live answer and the open question, after the last row");
  assert.deepEqual(at([a, mine], [a], [answered]), [undefined, ""], "the answer I gave in the card");
  assert.deepEqual(at([a, mine], [a], [open]), [undefined, "m-in"]);
  assert.deepEqual(at([a, mine], [a], [], [{ re: 7, text: "yes" }]), [undefined, "m-solid"], "known by its row");
  assert.deepEqual(at([a, n, mine], [a], [], [{ re: 7, text: "yes" }]), [undefined, "m-in", "m-solid"], "another's message that came with it is not mine");
  assert.deepEqual(at([a, { ...mine, waits: s(true) }], [a], [], [{ re: 7, text: "yes" }]), [undefined, "m-place"], "one that waits is as faded as it was in the queue");
  assert.deepEqual(at([a, { kind: "notice", text: "r" }], [a], [{ kind: "notice", text: "r" }]), [undefined, ""]);
  assert.deepEqual(at([a, { kind: "tools" }], [a], [live]), [undefined, ""], "an answer of calls alone was on the screen as it was written");
  assert.deepEqual(at([a, open], [a]), [undefined, "m-ask"]);
  assert.deepEqual(at([a, n], [a], [], [], [n]), [undefined, undefined], "a row drawn again");
});

test("the view glides to its new end frame by frame, counted as following all the way; the reader's wheel takes it there at once; less motion asked for: it jumps", async () => {
  const frames = [], real = Date.now;
  let ahead = 0;
  Date.now = () => real() + ahead;
  globalThis.requestAnimationFrame = (fn) => frames.push(fn);
  globalThis.cancelAnimationFrame = () => {};
  let calm = false;
  globalThis.matchMedia = () => ({ get matches() { return calm; } });
  try {
    const pg = page(), st = store();
    st.add("user", "hello");
    const v = pg.mount(st.answer);
    await drain();
    const dialog = pg.root.getElementById("dialog"), model = pg.kept.get("lead");
    const frame = (ms) => frames.shift()?.((now += ms));
    dialog.clientHeight = 400;
    dialog.scrollHeight = 2000;
    pg.mutate();
    assert.equal(dialog.scrollTop, 2000, "the first fill stands at its end at once (a browser clamps it)");
    assert.equal(frames.length, 0);
    ahead += 5000;
    dialog.scrollTop = 1600;
    dialog.fire("scroll");
    // a message of 100 px came
    dialog.scrollHeight = 2100;
    pg.mutate();
    assert.equal(dialog.scrollTop, 1600, "it has not jumped");
    let now = performance.now();
    const seen = [];
    for (let i = 0; i < 200 && frames.length > 0; i++) {
      frame(16);
      seen.push(dialog.scrollTop);
      dialog.fire("scroll");
      assert.equal(model.following, true);
    }
    assert.ok(seen.length > 5 && seen[0] > 1600 && seen[0] < 1700 && seen.every((y, i) => i === 0 || y >= seen[i - 1]), seen.join(" "));
    assert.equal(seen.at(-1), 1700);
    assert.equal(frames.length, 0, "at its place nothing runs");
    // the next one: the reader turns the wheel on the way
    dialog.scrollHeight = 2300;
    pg.mutate();
    now = performance.now();
    frame(16);
    dialog.fire("wheel");
    assert.equal(dialog.scrollTop, 2300);
    dialog.scrollTop = 1850;
    dialog.fire("scroll");
    assert.equal(model.following, false, "scrolled up from the end: the reader's");
    frame(16);
    assert.deepEqual([dialog.scrollTop, frames.length], [1850, 0], "and no glide goes on");
    // a message that comes between the turn of the wheel and the move it makes does not swallow that move
    ahead += 5000;
    dialog.scrollTop = 1900;
    dialog.fire("wheel");
    dialog.fire("scroll");
    assert.equal(model.following, true, "back at the end");
    dialog.fire("wheel");
    dialog.scrollHeight = 2320;
    pg.mutate();
    dialog.scrollTop = 1890;
    dialog.fire("scroll");
    assert.deepEqual([model.following, frames.length], [false, 0]);
    dialog.scrollHeight = 2300;
    dialog.scrollTop = 1850;
    ahead += 5000;
    (pg.root.getElementById("down").onclick)();
    assert.ok(frames.length === 1 && model.following);
    for (let i = 0; i < 200 && frames.length > 0; i++) frame(16);
    assert.equal(dialog.scrollTop, 1900);
    calm = true;
    dialog.scrollHeight = 2400;
    pg.mutate();
    assert.deepEqual([dialog.scrollTop, frames.length], [2400, 0]);
    v.unmount();
  } finally {
    Date.now = real;
    for (const k of ["requestAnimationFrame", "cancelAnimationFrame", "matchMedia"]) delete globalThis[k];
  }
});

// ─── the work of a drawing (#1520) ─────────────────────────────────────────

/** A store that answers as the chat does: digests of the newest rows (`history`), whole rows (`rows`), both in pages. */
function longStore() {
  const rows = [];
  const add = (role, content, more = {}) => rows.push({ id: rows.length + 1, role, content, attributes: { ts: 1000 + rows.length, ...more } });
  const digest = (r) => ({
    id: r.id,
    role: r.role,
    kind: r.kind ?? r.role,
    head: Array.from(r.content).slice(0, 120).join("").replace(/\n/g, " "),
    bytes: Array.from(r.content).length,
    attributes: r.attributes,
  });
  const answer = (p) => {
    if (p["type"] === "history") {
      const limit = p["limit"] ?? 200;
      if (typeof p["after"] === "number") return { rows: rows.filter((r) => r.id > p["after"]).slice(0, limit).map(digest), next: null, total: rows.length };
      const upTo = rows.filter((r) => p["before"] === undefined || r.id < p["before"]);
      const page = upTo.slice(-limit);
      return { rows: page.map(digest), next: page.length < upTo.length ? page[0].id : null, total: rows.length };
    }
    if (p["type"] === "rows") {
      const from = rows.filter((r) => r.id > (p["after"] ?? 0)), page = from.slice(0, p["limit"] ?? 200);
      return { rows: page.map((r) => ({ ...r })), next: page.length < from.length ? page.at(-1).id : null };
    }
    if (p["type"] === "status") return { current: null };
    if (p["type"] === "inquiries") return { inquiries: [] };
    return {};
  };
  return { rows, add, answer };
}

/** What `run` costs: regular expressions run, characters parsed and written as JSON, nodes made. */
async function counted(run) {
  const { parse, stringify } = JSON, exec = RegExp.prototype.exec, { createElement, createTextNode } = document;
  const n = { expressions: 0, json: 0, nodes: 0 };
  JSON.parse = (s, ...a) => ((n.json += String(s).length), parse(s, ...a));
  JSON.stringify = (v, ...a) => {
    const s = stringify(v, ...a);
    n.json += s === undefined ? 0 : s.length;
    return s;
  };
  RegExp.prototype.exec = function (s) {
    n.expressions++;
    return exec.call(this, s);
  };
  document.createElement = (t) => (n.nodes++, createElement(t));
  document.createTextNode = (t) => (n.nodes++, createTextNode(t));
  try {
    await run();
  } finally {
    Object.assign(JSON, { parse, stringify });
    RegExp.prototype.exec = exec;
    Object.assign(document, { createElement, createTextNode });
  }
  return n;
}

const sendCall = (target, type, more = {}) => JSON.stringify({ name: "send", arguments: { routing: { target_id: target }, type, ...more } });

/** A chat of 300 long rows: a message, an answer, a call and its reply, again and again. */
function longChat() {
  const st = longStore();
  const words = "these are many words of it ".repeat(70);
  for (let i = 0; i < 75; i++) {
    st.add("user", `do ${i}: ${words}`, { source: "web" });
    st.add("assistant", `done **${i}**: ${words}`);
    st.add("assistant", sendCall("files", "write", { path: `a${i}.txt`, content: words }));
    st.add("user", `[reply to ${4 * i + 3} · files write · ↑${4 * i + 3}]\n{"ok":true,"said":"${words}"}`, { source: "lead" });
  }
  return st;
}

/** Lets all that is asked for be read and drawn. */
const settled = async (pg) => {
  await drain();
  while (pg.t.fire() > 0) await drain();
};

test("a chat of 300 long rows reads and shapes only what is new when calls and their replies come (#1520)", async () => {
  const pg = page(), st = longChat();
  let rows = 0;
  const v = pg.mount((p) => {
    const r = st.answer(p);
    if (Array.isArray(r.rows)) rows += r.rows.length;
    return r;
  });
  await settled(pg);
  const dialog = pg.root.getElementById("dialog");
  assert.equal(dialog.querySelectorAll("details.tools").length, 75);
  const from = pg.calls.length;
  rows = 0;
  const cost = await counted(async () => {
    for (let i = 0; i < 10; i++) {
      st.add("assistant", sendCall("files", "read", { path: `b${i}.txt` }));
      pg.emit({ source: "lead", type: "send" });
      await settled(pg);
      st.add("user", `[reply to ${st.rows.length} · files read · ↑${st.rows.length}]\n{"content":"${"text ".repeat(100)}"}`, { source: "lead" });
      pg.emit({ source: "lead", type: "send" });
      await settled(pg);
    }
  });
  const sent = pg.calls.slice(from).filter((c) => c["type"] === "history" || c["type"] === "rows");
  const said = JSON.stringify({ ...cost, calls: sent.length, rows });
  // the last group: the ten calls with their answers
  const last = dialog.querySelectorAll("details.tools").at(-1);
  openBox(last);
  assert.equal(last.querySelectorAll(".call").length, 11, said);
  assert.equal(last.querySelectorAll(".run").length, 0);
  // twenty looks for new rows, each one small read, and the whole texts of the new rows that are long
  assert.ok(sent.every((c) => typeof c["after"] === "number"), `only what is new is asked for: ${said}`);
  assert.ok(sent.length <= 40, said);
  assert.ok(rows <= 40, said);
  assert.ok(cost.json < 100_000, said);
  // (each drawing looks at the first words of its rows, 300 of them, a few times)
  assert.ok(cost.expressions < 30_000, said);
  v.unmount();
});

test("rows that come one by one are drawn as all of them read at once are (#1520)", async () => {
  let seed = 11;
  const rnd = (n) => (seed = (seed * 48271) % 2147483647) % n;
  const long = "and so on ".repeat(30);
  const kinds = [
    (st) => st.add("user", `do it ${rnd(9) > 4 ? long : ""}`, { source: "web" }),
    (st) => st.add("user", "[from planner · msg 4] the plan", { source: "planner" }),
    (st) => st.add("assistant", `so **${st.rows.length}** ${rnd(9) > 4 ? long : ""}`),
    (st) => st.add("assistant", `first this\n${sendCall("files", "read", { path: long })}`),
    (st) => st.add("assistant", [sendCall("files", "read"), sendCall("shell", "run", { cmd: "ls" })].slice(rnd(2)).join("\n")),
    (st) => st.add("user", `[reply to ${Math.max(1, st.rows.length - rnd(3))} · files read · ↑${Math.max(1, st.rows.length - rnd(3))}]\n${rnd(2) ? long : '{"error":"gone"}'}`, { source: "lead" }),
    (st) => st.add("user", `[reply to ${st.rows.length} · shell run · ↑${st.rows.length}]\n{"job_id":${st.rows.length}}`, { source: "lead" }),
    (st) => st.add("user", "[exec job 3 ended] exit 0", { source: "lead" }),
    (st) => (st.add("user", "a late one", { source: "lead" }), (st.rows.at(-1).kind = "late")),
    (st) => (st.add("user", "look again", { source: "lead" }), (st.rows.at(-1).kind = "notice")),
    (st) => (st.add("assistant", sendCall("files", "list")), (st.rows.at(-1).kind = "attempt")),
    (st) => (st.add("assistant", "thought of it"), (st.rows.at(-1).thinking = long)),
    (st) => (st.add(null, "panel"), (st.rows.at(-1).kind = rnd(2) ? "embed" : "unembed")),
    (st) => (st.add("user", "cleared"), (st.rows.at(-1).kind = "clear")),
  ];
  const see = (n) => (n instanceof Text_ ? n.data : { tag: n.tagName, cls: n.className.split(" ").filter((c) => !/^m-/.test(c)).join(" "), in: n.children.map(see) });
  const all = (pg) => {
    const dialog = pg.root.getElementById("dialog");
    dialog.querySelectorAll("details").forEach(openBox);
    return dialog.children.map(see);
  };
  for (let chat = 0; chat < 25; chat++) {
    const st = longStore(), pg = page();
    // an answer names the row its request ended with; the chat's rows stand in its order
    const read = (p) => {
      const r = st.answer(p);
      if (p["type"] === "history") r.rows = chatState.sentOrder(r.rows).map((x) => (st.rows[x.id - 1].thinking ? { ...x, has_thinking: true } : x));
      return r;
    };
    const v = pg.mount(read);
    await settled(pg);
    for (let i = 0; i < 30; i++) {
      for (let n = rnd(3); n >= 0; n--) {
        kinds[rnd(kinds.length)](st);
        const r = st.rows.at(-1);
        if (r.role === "assistant" && r.id > 1) r.parent = Math.max(1, r.id - 1 - rnd(3));
      }
      pg.emit({ source: "lead", type: "send" });
      await settled(pg);
    }
    const grown = all(pg);
    v.unmount();
    const other = page(), w = other.mount(read);
    await settled(other);
    assert.deepEqual(grown, all(other), JSON.stringify(st.rows.map((r) => [r.id, r.role, r.kind, r.parent, r.content.slice(0, 40)])));
    w.unmount();
  }
});

test("the held rows are read again after a fold, a clear, a count that is another, and a reconnect, and what is drawn is right (#1520)", async () => {
  const pg = page(), st = longStore();
  st.add("user", "one", { source: "web" });
  st.add("assistant", "two");
  const v = pg.mount(st.answer);
  await settled(pg);
  const look = async () => {
    const from = pg.calls.length;
    pg.emit({ source: "lead", type: "send" });
    await settled(pg);
    return pg.calls.slice(from).filter((c) => c["type"] === "history").map((c) => (c["after"] === undefined ? "all" : "new"));
  };
  assert.deepEqual(await look(), ["new"], "nothing came: one small read");
  st.add("user", "three", { source: "web" });
  assert.deepEqual(await look(), ["new"]);
  assert.deepEqual(bubbles(pg.root), ["one", "two", "three"]);
  for (const kind of ["fold", "clear"]) {
    st.add("user", kind);
    st.rows.at(-1).kind = kind;
    assert.ok((await look()).includes("all"), kind);
    assert.deepEqual(await look(), ["new"], `${kind}: read once`);
  }
  // another store under the same chat: fewer rows, other texts
  st.rows.splice(0, st.rows.length);
  st.add("user", "other", { source: "web" });
  assert.ok((await look()).includes("all"));
  assert.deepEqual(bubbles(pg.root), ["other"]);
  // one with as many rows, seen after the socket came back
  st.rows[0].content = "another";
  pg.reconnect();
  await settled(pg);
  assert.deepEqual(bubbles(pg.root), ["another"]);
  v.unmount();
});

test("dropped events read the digests again, not the whole texts; those of another store go (#1520)", async () => {
  const pg = page(), st = longChat();
  const v = pg.mount(st.answer);
  await settled(pg);
  const back = async () => {
    const from = pg.calls.length;
    pg.reconnect();
    await settled(pg);
    return pg.calls.slice(from).filter((c) => c["type"] === "rows").length;
  };
  assert.equal(await back(), 0, "no stored row changed: none is read whole again");
  st.rows[297].content = `said otherwise: ${"x".repeat(st.rows[297].content.length - 16)}`;
  assert.ok((await back()) > 0);
  assert.ok(dialogText(pg.root).includes("said otherwise"));
  v.unmount();
});

test("the texts of a group of calls are made when it is opened, and stay when it is closed (#1520)", async () => {
  const pg = page(), st = longStore();
  st.add("assistant", sendCall("files", "read", { path: "a.txt" }));
  st.add("user", '[reply to 1 · files read · ↑1]\n{"error":"no such file"}', { source: "lead" });
  const v = pg.mount(st.answer);
  await settled(pg);
  const box = pg.root.getElementById("dialog").querySelector("details.tools"), sum = box.querySelector("summary");
  assert.equal(box.querySelectorAll("pre").length, 0);
  assert.equal(box.querySelector(".ct").textContent, "files read");
  // by a press: they are there before it opens
  sum.onclick();
  const texts = box.querySelectorAll("pre");
  assert.ok(texts.some((p) => p.textContent.includes("no such file") && p.classList.contains("bad")));
  openBox(box);
  box.open = false;
  box.fire("toggle");
  openBox(box);
  assert.deepEqual(box.querySelectorAll("pre"), texts, "the same nodes, once");
  v.unmount();
});

/** A page whose frames the test draws: `frame()` runs what waits for the next one. */
function framed() {
  const pg = page(), due = new Map();
  let n = 0;
  globalThis.requestAnimationFrame = (fn) => (due.set(++n, fn), n);
  globalThis.cancelAnimationFrame = (id) => due.delete(id);
  const frame = () => {
    const now = [...due.values()];
    due.clear();
    for (const fn of now) fn();
    return now.length;
  };
  const off = () => {
    delete globalThis.requestAnimationFrame;
    delete globalThis.cancelAnimationFrame;
  };
  const part = (type, more) => pg.emit({ source: "lead", client_id: "timer", type, ...more });
  return { ...pg, frame, off, part, waiting: () => due.size };
}

test("an answer of 40,000 characters in pieces is drawn once a frame, and its code is coloured about once (#1520)", async () => {
  const text = `Here:\n\`\`\`rust\n${Array.from({ length: 1000 }, (_, i) => `    let row_${i} = "v${i}"; // step ${i}`).join("\n")}\n\`\`\`\nDone.`;
  const draw = async (pieces, perFrame) => {
    const pg = framed(), st = store();
    try {
      const v = pg.mount(st.answer);
      await settled(pg);
      let changed = 0;
      pg.part("part_start", { kind: "text", stream_id: "a" });
      const bubble = pg.root.getElementById("dialog").querySelectorAll(".msg").at(-1);
      const cost = await counted(async () => {
        const size = Math.ceil(text.length / pieces);
        for (let i = 0; i < pieces; i++) {
          const before = bubble.textContent;
          pg.part("part_delta", { stream_id: "a", text: text.slice(i * size, (i + 1) * size) });
          if (bubble.textContent !== before) changed++;
          if (i % perFrame === perFrame - 1) pg.frame();
        }
        pg.part("part_end", { stream_id: "a", ok: true });
      });
      assert.equal(pg.waiting(), 0, "the end is drawn at once");
      const shown = bubble.textContent;
      assert.ok(shown.includes('let row_999 = "v999"; // step 999') && shown.includes("Done."));
      v.unmount();
      return { ...cost, changed };
    } finally {
      pg.off();
    }
  };
  const once = await draw(1, 1), many = await draw(800, 4);
  const said = JSON.stringify({ characters: text.length, once, many });
  assert.equal(many.changed, 0, `no piece is drawn outside a frame: ${said}`);
  assert.ok(many.nodes < 2 * once.nodes, said);
  assert.ok(many.expressions < 3 * once.expressions, said);
});

test("a hidden page draws no piece and is whole when it is seen again, and when the part ends; with no frames each piece is drawn (#1520)", async () => {
  const pg = framed(), st = store();
  const v = pg.mount(st.answer);
  await settled(pg);
  pg.part("part_start", { kind: "text", stream_id: "a" });
  for (const text of ["one ", "two ", "three"]) pg.part("part_delta", { stream_id: "a", text });
  assert.equal(bubbles(pg.root).at(-1), "");
  assert.equal(pg.frame(), 1, "one drawing waits, however many pieces came");
  assert.equal(bubbles(pg.root).at(-1), "one two three");
  pg.part("part_delta", { stream_id: "a", text: " four" });
  pg.part("part_end", { stream_id: "a", ok: true });
  assert.equal(bubbles(pg.root).at(-1), "one two three four", "ended while hidden");
  assert.equal(pg.frame(), 0);
  // a view that went draws nothing more
  pg.part("part_start", { kind: "text", stream_id: "b" });
  pg.part("part_delta", { stream_id: "b", text: "late" });
  v.unmount();
  assert.equal(pg.waiting(), 0);
  pg.off();
});

test("a thought being written is put in its box only while that is open, and once it ends (#1520)", async () => {
  const pg = framed(), st = store();
  const v = pg.mount(st.answer);
  await settled(pg);
  pg.part("part_start", { kind: "thinking", stream_id: "t" });
  const box = pg.root.getElementById("dialog").querySelector("details.think"), body = box.children[1];
  let writes = 0;
  const set = Object.getOwnPropertyDescriptor(El.prototype, "textContent");
  Object.defineProperty(body, "textContent", { get: () => set.get.call(body), set: (t) => (writes++, set.set.call(body, t)) });
  const piece = (text) => {
    pg.part("part_delta", { stream_id: "t", text });
    pg.frame();
  };
  for (let i = 0; i < 50; i++) piece(`${i} `);
  assert.equal(writes, 0, "closed");
  box.querySelector("summary").onclick();
  openBox(box);
  assert.ok(body.textContent.endsWith("48 49 "), "all of it as it opens");
  assert.equal(writes, 1);
  piece("more");
  assert.ok(body.textContent.endsWith("49 more"));
  box.open = false;
  piece(" unseen");
  assert.equal(writes, 2);
  pg.part("part_end", { stream_id: "t", ok: true });
  assert.ok(body.textContent.endsWith("49 more unseen"));
  assert.equal(writes, 3);
  v.unmount();
  pg.off();
});
