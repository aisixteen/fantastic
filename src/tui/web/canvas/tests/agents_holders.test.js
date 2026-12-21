import { test } from "node:test";
import assert from "node:assert/strict";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";

// THE HOLDERS' COUNTS ON THE AGENT LIST (#1002): an exec agent's row shows its live jobs ("2 jobs"), a
// scheduler's row its schedules and the next one's time. The page's leg reads them from the holder
// (`ctx.page.jobs` = its `status`, `ctx.page.schedules` = its `list`) and reads again on the holder's
// own events (`ctx.page.watch`); an ended job leaves.



const node = (id, handler_module, children = []) => (handler_module === undefined ? { id, children } : { id, handler_module, children });
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));
};

test("the holders are the tree's exec agents and schedulers, at any depth", () => {
  const tree = node("root", "core.tools", [node("lead", "ai_chat.tools", [node("worker_exec", "exec_bridge.tools"), node("cadencer", "scheduler.tools")]), node("files", "file_bridge.tools")]);
  assert.deepEqual({ ...api.holdersOf(tree, {}) }, { worker_exec: "jobs", cadencer: "schedules" });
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

test("what re-reads a holder: its job, monitor and schedule events, never a progress line or another call's copy", () => {
  for (const t of ["job_started", "job_done", "monitor", "unmonitor", "monitor_dead"]) assert.equal(api.holderHeard("jobs", { type: t }), true, t);
  for (const t of ["progress", "status", "start", "last_cmd"]) assert.equal(api.holderHeard("jobs", { type: t }), false, t);
  for (const t of ["scheduled", "unscheduled", "paused", "resumed", "schedule_fired"]) assert.equal(api.holderHeard("schedules", { type: t }), true, t);
  for (const t of ["list", "schedule", "history"]) assert.equal(api.holderHeard("schedules", { type: t }), false, t);
  assert.equal(api.holderHeard("jobs", { type: "job_done", error: "refused" }), false, "a refusal is no event");
});

test("treeRows carries a holder's count on its row", () => {
  const tree = node("root", undefined, [node("worker_exec", "exec_bridge.tools")]);
  const rows = api.treeRows(tree, {}, {}, {}, {}, null, { counts: { worker_exec: "2 jobs" } });
  assert.deepEqual(Array.from(rows, (r) => `${r.id}:${r.count}`), ["root:", "worker_exec:2 jobs"]);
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
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  setAttribute() {}
  addEventListener() {}
  getBoundingClientRect() {
    return { top: 0, left: 0, right: 0, bottom: 0 };
  }
  querySelectorAll() {
    return [];
  }
}

// the mounted module draws with this page's document
globalThis.document = { createElement: () => new El() };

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
        ...(holders.monitors ? { monitors: (id) => (reads.push(`monitors ${id}`), Promise.resolve(holders.monitors[id] ?? { error: "no line", reason: "unauthorized" })) } : {}),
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
  const jobs = { worker_exec: { jobs: [running(7)] } };
  const tree = node("root", "core.tools", [node("lead", "ai_chat.tools", [node("worker_exec", "exec_bridge.tools")])]);
  const list = start(tree, ["lead"], { jobs });
  await flush();
  try {
    assert.deepEqual(list.shown(), { worker_exec: "1 job" });
    assert.deepEqual(list.watching(), ["worker_exec"], "the page's leg hears the exec agent's own events");
    jobs["worker_exec"] = { jobs: [running(7), running(8)] };
    await list.emit("worker_exec", { type: "job_started", job_id: 8, command: "cargo", args: ["test"] });
    assert.deepEqual(list.shown(), { worker_exec: "2 jobs" });
    // an output line reads nothing again
    const before = list.reads.length;
    await list.emit("worker_exec", { type: "progress", job_id: 8, n: 1, line: "Compiling", stream: "stdout" });
    assert.equal(list.reads.length, before, "a progress line is no read");
    jobs["worker_exec"] = { jobs: [{ ...running(7), status: "done", exit_code: 0 }, { ...running(8), status: "failed", exit_code: 1 }] };
    await list.emit("worker_exec", { type: "job_done", job_id: 8, exit_code: 1, ok: false });
    assert.deepEqual(list.shown(), {}, "both ended: the row shows no count");
  } finally {
    list.unmount();
  }
  assert.deepEqual(list.watching(), [], "the unmount ends the holders' watches");
});

test("a scheduler shows its schedules and the next run; a change it publishes reads it again", async () => {
  const now = Date.now() / 1000;
  const schedules = { cadencer: { schedules: [{ id: "s1", next_run: now + 290 }] } };
  const tree = node("root", "core.tools", [node("lead", "ai_chat.tools", [node("cadencer", "scheduler.tools")])]);
  const list = start(tree, ["lead"], { schedules });
  await flush();
  try {
    assert.deepEqual(list.shown(), { cadencer: "1 schedule · next 5m" });
    schedules["cadencer"] = { schedules: [{ id: "s1", next_run: now + 290 }, { id: "s2", next_run: now + 50 }] };
    await list.emit("cadencer", { type: "scheduled", schedule_id: "s2" });
    assert.deepEqual(list.shown(), { cadencer: "2 schedules · next 1m" });
    schedules["cadencer"] = { schedules: [] };
    await list.emit("cadencer", { type: "unscheduled", schedule_id: "s1" });
    assert.deepEqual(list.shown(), {});
  } finally {
    list.unmount();
  }
});

test("a holder the page's leg may not read (no line) shows nothing, and the list draws on", async () => {
  const tree = node("root", "core.tools", [node("lead", "ai_chat.tools", [node("worker_exec", "exec_bridge.tools"), node("cadencer", "scheduler.tools")])]);
  const list = start(tree, ["lead"], {});
  await flush();
  try {
    assert.deepEqual(list.reads.sort(), ["list cadencer", "status worker_exec"]);
    assert.deepEqual(list.shown(), {});
  } finally {
    list.unmount();
  }
});

test("a holder that leaves the tree is heard no more; one that comes is read", async () => {
  const jobs = { worker_exec: { jobs: [running(1)] }, exec: { jobs: [running(2), running(3)] } };
  const list = start(node("root", "core.tools", [node("lead", "ai_chat.tools", [node("worker_exec", "exec_bridge.tools")])]), ["lead"], { jobs });
  await flush();
  try {
    assert.deepEqual(list.watching(), ["worker_exec"]);
    await list.change(node("root", "core.tools", [node("lead", "ai_chat.tools", [node("exec", "exec_bridge.tools")])]));
    assert.deepEqual(list.watching(), ["exec"]);
    assert.deepEqual(list.shown(), { exec: "2 jobs" });
  } finally {
    list.unmount();
  }
});

test("a page with no holder reads (an older host) draws the list with no counts", async () => {
  const list = start(node("root", "core.tools", [node("worker_exec", "exec_bridge.tools")]), [], { jobs: { worker_exec: { jobs: [running(1)] } } }, false);
  await flush();
  try {
    assert.deepEqual(list.reads, []);
    assert.deepEqual(list.shown(), {});
  } finally {
    list.unmount();
  }
});

// #1290: a chat's row shows the jobs and monitors it runs, read from the holders' rows that name it
test("what each agent runs: the holders' live jobs and running monitors counted by their starter", () => {
  const status = { jobs: [running(1), { ...running(2), starter: "lead" }, { ...running(3), starter: "lead" }, { ...running(4), starter: "lead", status: "done" }, { ...running(5), starter: "lead", pty: true }] };
  const mons = { monitors: [{ monitor_id: 9, starter: "lead", status: "running" }, { monitor_id: 10, starter: "lead", status: "dead" }, { monitor_id: 11, starter: null, status: "running" }] };
  const by = api.startedBy(status, mons);
  assert.deepEqual({ ...by.jobs }, { lead: 2 });
  assert.deepEqual({ ...by.monitors }, { lead: 1 });
  assert.equal(api.startedText(2, 1), "2 jobs \u00b7 1 monitor");
  assert.equal(api.startedText(0, 1), "1 monitor");
  assert.equal(api.startedText(0, 0), "");
  const sums = { a: { kind: "jobs", sum: 2, by }, b: { kind: "jobs", sum: 1, by: { jobs: { lead: 1, w: 1 }, monitors: {} } }, s: { kind: "schedules", sum: { n: 1, next: null } } };
  assert.deepEqual({ ...api.startedCounts(sums) }, { lead: "3 jobs \u00b7 1 monitor", w: "1 job" });
});

test("a chat with one running job and one monitor shows both on its row; they leave when the job ends", async () => {
  const jobs = { worker_exec: { jobs: [{ ...running(7), starter: "lead" }] } };
  const monitors = { worker_exec: { monitors: [{ monitor_id: 9, job_id: 7, starter: "lead", status: "running" }] } };
  const tree = node("root", "core.tools", [node("lead", "ai_chat.tools", [node("worker_exec", "exec_bridge.tools")])]);
  const list = start(tree, ["lead"], { jobs, monitors });
  await flush();
  try {
    assert.deepEqual(list.shown(), { lead: "1 job \u00b7 1 monitor", worker_exec: "1 job" });
    assert.ok(list.reads.includes("monitors worker_exec"), "the exec agent's monitors are read");
    jobs["worker_exec"] = { jobs: [{ ...running(7), starter: "lead", status: "done", exit_code: 0 }] };
    monitors["worker_exec"] = { monitors: [] };
    await list.emit("worker_exec", { type: "job_done", job_id: 7, exit_code: 0, ok: true });
    assert.deepEqual(list.shown(), {}, "the job ended and its monitor with it");
  } finally {
    list.unmount();
  }
});
