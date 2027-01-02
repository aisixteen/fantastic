import { test } from "node:test";
import assert from "node:assert/strict";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";
import { Ws } from "../src/client/ws.js";
import { encodeFrame } from "../src/client/frame.js";
import { fakeSockets } from "./fake_ws.js";
import { fakeClock } from "./testkit.js";

// THE HOLDERS' COUNTS ON THE AGENT LIST (#1002): an exec agent's row shows its live jobs ("2 jobs"), a
// scheduler's row its schedules and the next one's time. The page's leg reads them from the holder
// (`ctx.page.jobs` = its `status`, `ctx.page.schedules` = its `list`) and reads again when the list's agent
// says that a job started or ended, or on the scheduler's own events (`ctx.page.watch`); an ended job leaves.



const node = (id, handler_module, children = []) => (handler_module === undefined ? { id, children } : { id, handler_module, children });
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));
};

test("the holders are the tree's exec agents and schedulers, at any depth", () => {
  const tree = node("root", "core.tools", [node("chat", "ai_chat.tools", [node("box", "exec_bridge.tools"), node("timer", "scheduler.tools")]), node("files", "file_bridge.tools")]);
  assert.deepEqual({ ...api.holdersOf(tree, {}) }, { box: "jobs", timer: "schedules" });
});

test("live jobs: running and stopping pipe jobs; an ended job and a PTY job are not counted", () => {
  const reply = {
    jobs: [
      { job_id: 1, status: "running", pty: false },
      { job_id: 2, status: "stopping", pty: false },
      { job_id: 3, status: "done", pty: false },
      { job_id: 4, status: "failed", pty: false },
      { job_id: 5, status: "running", pty: true },
    ],
  };
  assert.deepEqual(Array.from(api.liveJobs(reply), (j) => j.job_id), [1, 2]);
  assert.equal(api.liveJobs({ error: "no line" }).length, 0);
});

test("the row's words: a job count, a schedule count with the next unpaused run", () => {
  assert.equal(api.countText("jobs", 0, 0), "", "no job: no count");
  assert.equal(api.countText("jobs", 1, 0), "1 job");
  assert.equal(api.countText("jobs", 2, 0), "2 jobs");
  const now = 1000;
  const sum = api.scheduleSum({ schedules: [{ next_run: now + 3600 * 3 }, { next_run: now + 290 }, { next_run: now + 10, paused: true }] });
  assert.deepEqual({ ...sum }, { n: 3, next: now + 290 }, "a paused schedule counts, its next run does not");
  assert.equal(api.countText("schedules", sum, now), "3 schedules · next 5m");
  assert.equal(api.countText("schedules", api.scheduleSum({ schedules: [{ next_run: now + 30, paused: true }] }), now), "1 schedule", "all paused: no next");
  assert.equal(api.countText("schedules", api.scheduleSum({ schedules: [] }), now), "");
  assert.equal(api.untilText(now - 5, now), "now");
  assert.equal(api.untilText(now + 7200, now), "2h");
});

test("what re-reads a scheduler: its schedule events, never a call's copy", () => {
  for (const t of ["scheduled", "unscheduled", "paused", "resumed", "schedule_fired"]) assert.equal(api.schedulesHeard({ type: t }), true, t);
  for (const t of ["list", "schedule", "history"]) assert.equal(api.schedulesHeard({ type: t }), false, t);
  assert.equal(api.schedulesHeard({ type: "scheduled", error: "refused" }), false, "a refusal is no event");
});

test("treeRows carries a holder's count on its row", () => {
  const tree = node("root", undefined, [node("box", "exec_bridge.tools")]);
  const rows = api.treeRows(tree, {}, {}, {}, {}, null, { counts: { box: "2 jobs" } });
  assert.deepEqual(Array.from(rows, (r) => `${r.id}:${r.count}`), ["root:", "box:2 jobs"]);
});

// A DOM element just deep enough for the list: children, text, class; any other method is a no-op.
class El {
  children = [];
  className = "";
  dataset = {};
  style = { setProperty() {} };
  hidden = false;
  scrollTop = 0;
  text = "";
  parentNode = null;
  get textContent() {
    return this.text;
  }
  set textContent(v) {
    this.text = v;
    if (v === "") this.children = [];
  }
  set innerHTML(_v) {}
  insertBefore(c, at) {
    this.children.splice(at === null ? this.children.length : this.children.indexOf(at), 0, c);
    c.parentNode = this;
    return c;
  }
  appendChild(c) {
    return this.insertBefore(c, null);
  }
  remove() {
    this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
  }
  setAttribute() {}
  addEventListener() {}
  removeEventListener() {}
  getBoundingClientRect() {
    return { top: 0, left: 0, right: 0, bottom: 0 };
  }
  querySelectorAll() {
    return [];
  }
}

// the mounted module draws with this page's document
globalThis.document = { createElement: () => new El() };
globalThis.window = { addEventListener() {}, removeEventListener() {} };

function start(first, chats, holders, withPage = true) {
  let tree = first;
  let heard = () => {};
  const ids = {};
  const byId = (id) => {
    if (!ids[id]) {
      ids[id] = new El();
      ids[id].parentNode = new El();
    }
    return ids[id];
  };
  const reads = [];
  const ears = {};
  const page = withPage
    ? {
        skin: "",
        jobs: (id) => (reads.push(`status ${id}`), Promise.resolve(holders.jobs?.[id] ?? { error: "no line", reason: "unauthorized" })),
        schedules: (id) => (reads.push(`list ${id}`), Promise.resolve(holders.schedules?.[id] ?? { error: "no line", reason: "unauthorized" })),
        watch: (id, fn) => {
          (ears[id] ||= []).push(fn);
          return () => {
            ears[id] = (ears[id] || []).filter((f) => f !== fn);
          };
        },
      }
    : { skin: "" };
  const mount = api.mount;
  const unmount = mount({
    id: "agents",
    root: { appendChild() {}, getElementById: byId },
    body: new El(),
    page,
    agent: {
      call: (p) =>
        Promise.resolve(p.type === "tree" ? { id: tree.id, tree } : p.type === "chats" ? { tree: chats } : p.type === "inquiries" ? { inquiries: [] } : {}),
      reflect: () => Promise.resolve({}),
      on: (fn) => ((heard = fn), () => {}),
    },
    bus: { on: () => () => {}, post: () => {} },
  });
  // each row's count as drawn now: {row id: its count}
  const shown = () => {
    const out = {};
    const walk = (e, row) => {
      const id = e.dataset["id"] ?? row;
      if (e.className === "cnt") out[id] = e.textContent;
      e.children.forEach((k) => walk(k, id));
    };
    walk(byId("tree"), "");
    walk(byId("pins"), "");
    return out;
  };
  return {
    shown,
    reads,
    watching: () => Object.keys(ears).filter((k) => (ears[k] || []).length > 0).sort(),
    /** the list's own agent says something */
    told: async (ev) => {
      heard(ev);
      await flush();
    },
    emit: async (id, ev) => {
      (ears[id] || []).forEach((fn) => fn(ev));
      await flush();
    },
    change: async (next) => {
      tree = next;
      heard({ type: "tree_changed" });
      await flush();
    },
    unmount,
  };
}

const running = (id) => ({ job_id: id, status: "running", exit_code: null, started_at: 1, pty: false });

test("an exec agent with a running job shows the count; a second job adds to it; ended jobs leave", async () => {
  const jobs = { box: { jobs: [running(7)] } };
  const tree = node("root", "core.tools", [node("chat", "ai_chat.tools", [node("box", "exec_bridge.tools")])]);
  const list = start(tree, ["chat"], { jobs });
  await flush();
  try {
    assert.deepEqual(list.shown(), { box: "1 job" });
    assert.deepEqual(list.watching(), [], "the exec agent itself is not watched: all its output would come");
    jobs["box"] = { jobs: [running(7), running(8)] };
    await list.told({ type: "status_changed", agent: "box", phase: "running" });
    assert.deepEqual(list.shown(), { box: "2 jobs" });
    // a chat's status reads no jobs
    const before = list.reads.length;
    await list.told({ type: "status_changed", agent: "chat", phase: "thinking" });
    assert.equal(list.reads.length, before, "a chat's status is no read");
    jobs["box"] = { jobs: [{ ...running(7), status: "done", exit_code: 0 }, { ...running(8), status: "failed", exit_code: 1 }] };
    await list.told({ type: "status_changed", agent: "box", phase: "done" });
    assert.deepEqual(list.shown(), {}, "both ended: the row shows no count");
  } finally {
    list.unmount();
  }
});

test("a scheduler shows its schedules and the next run; a change it publishes reads it again", async () => {
  const now = Date.now() / 1000;
  const schedules = { timer: { schedules: [{ id: "s1", next_run: now + 290 }] } };
  const tree = node("root", "core.tools", [node("chat", "ai_chat.tools", [node("timer", "scheduler.tools")])]);
  const list = start(tree, ["chat"], { schedules });
  await flush();
  try {
    assert.deepEqual(list.shown(), { timer: "1 schedule · next 5m" });
    schedules["timer"] = { schedules: [{ id: "s1", next_run: now + 290 }, { id: "s2", next_run: now + 50 }] };
    await list.emit("timer", { type: "scheduled", schedule_id: "s2" });
    assert.deepEqual(list.shown(), { timer: "2 schedules · next 1m" });
    schedules["timer"] = { schedules: [] };
    await list.emit("timer", { type: "unscheduled", schedule_id: "s1" });
    assert.deepEqual(list.shown(), {});
    assert.deepEqual(list.watching(), ["timer"]);
  } finally {
    list.unmount();
  }
  assert.deepEqual(list.watching(), [], "the unmount ends the scheduler's watch");
});

test("a holder the page's leg may not read (no line) shows nothing, and the list draws on", async () => {
  const tree = node("root", "core.tools", [node("chat", "ai_chat.tools", [node("box", "exec_bridge.tools"), node("timer", "scheduler.tools")])]);
  const list = start(tree, ["chat"], {});
  await flush();
  try {
    assert.deepEqual(list.reads.sort(), ["list timer", "status box"]);
    assert.deepEqual(list.shown(), {});
  } finally {
    list.unmount();
  }
});

test("a holder that leaves the tree is heard no more; one that comes is read", async () => {
  const jobs = { box: { jobs: [running(1)] }, exec: { jobs: [running(2), running(3)] } };
  const list = start(node("root", "core.tools", [node("chat", "ai_chat.tools", [node("box", "exec_bridge.tools")])]), ["chat"], { jobs });
  await flush();
  try {
    assert.deepEqual(list.shown(), { box: "1 job" });
    await list.change(node("root", "core.tools", [node("chat", "ai_chat.tools", [node("exec", "exec_bridge.tools"), node("timer", "scheduler.tools")])]));
    assert.deepEqual(list.watching(), ["timer"]);
    assert.deepEqual(list.shown(), { exec: "2 jobs" });
    const before = list.reads.length;
    await list.told({ type: "status_changed", agent: "box", phase: "done" });
    assert.equal(list.reads.length, before, "the one that left is not read");
    await list.change(node("root", "core.tools", [node("chat", "ai_chat.tools", [node("exec", "exec_bridge.tools")])]));
    assert.deepEqual(list.watching(), []);
  } finally {
    list.unmount();
  }
});

test("a page with no holder reads (an older host) draws the list with no counts", async () => {
  const list = start(node("root", "core.tools", [node("box", "exec_bridge.tools")]), [], { jobs: { box: { jobs: [running(1)] } } }, false);
  await flush();
  try {
    assert.deepEqual(list.reads, []);
    assert.deepEqual(list.shown(), {});
  } finally {
    list.unmount();
  }
});

// #1522: the page has ONE watch on an agent, whoever asked for it. The list held one on every exec agent, so their whole
// output came to the page, and a terminal whose view was closed kept a viewer that reads nothing: past its limit it
// stopped its program
test("an exec agent's output comes only while its terminal is open, and the closed terminal is given back (#1522)", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory });
  const s = f.last();
  s.open();
  const tree = node("root", "core.tools", [node("chat", "ai_chat.tools", [node("box", "exec_bridge.tools")])]);
  const jobs = { jobs: [running(7)] };
  let heard = () => {}, reads = 0;
  const vm = new api.AgentsVM({
    id: "agents",
    bus: { post() {}, on: () => () => {} },
    clock: fakeClock(0),
    page: { jobs: () => (reads++, Promise.resolve(jobs)), schedules: () => Promise.resolve({}), watch: (id, fn) => ws.watch(id, fn) },
    agent: {
      call: (p) => Promise.resolve(p.type === "tree" ? { tree } : p.type === "chats" ? { tree: ["chat"] } : { inquiries: [] }),
      reflect: () => Promise.resolve({}),
      on: (fn) => ((heard = fn), () => {}),
    },
  });
  await flush();
  // the server sends an agent's events while the socket watches it
  let bytes = 0;
  const print = () => {
    const watched = s.frames("watch").filter((w) => w.src === "box").length > s.frames("unwatch").filter((w) => w.src === "box").length;
    for (let i = 0; watched && i < 250; i++) {
      const ev = { type: "event", src: "box", payload: { type: "output", job_id: 9, data: "x".repeat(4096) } };
      bytes += encodeFrame(ev).data.length;
      s.push(ev);
    }
    return bytes;
  };
  assert.equal(print(), 0, "no terminal is open: none of its output comes");
  const close = ws.watch("box", () => {});
  assert.ok(print() > 1_000_000, "its terminal reads it");
  close();
  assert.deepEqual(s.frames("unwatch").map((w) => w.src), ["box"], "the view that read it left");
  // the count stays live by what the list itself is told
  assert.equal(vm.counts.value["box"], "1 job");
  jobs.jobs.push(running(8));
  heard({ type: "status_changed", agent: "box", phase: "running" });
  heard({ type: "status_changed", agent: "box", phase: "running" });
  await flush();
  assert.equal(vm.counts.value["box"], "2 jobs");
  assert.deepEqual(vm.status.value, {}, "an exec agent has no state of a chat");
  vm.dispose();
  ws.close();
});
