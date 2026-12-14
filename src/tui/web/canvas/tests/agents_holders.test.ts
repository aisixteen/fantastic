import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE HOLDERS' COUNTS ON THE AGENT LIST (#1002): an exec agent's row shows its live jobs ("2 jobs"), a
// scheduler's row its schedules and the next one's time. The page's leg reads them from the holder
// (`ctx.page.jobs` = its `status`, `ctx.page.schedules` = its `list`) and reads again on the holder's
// own events (`ctx.page.watch`); an ended job leaves.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

type Api = {
  holdersOf(n: unknown, out: Record<string, string>): Record<string, string>;
  liveJobs(reply: unknown): unknown[];
  scheduleSum(reply: unknown): { n: number; next: number | null };
  countText(kind: string, sum: unknown, now: number): string;
  holderHeard(kind: string, ev: unknown): boolean;
  untilText(ts: number, now: number): string;
  treeRows(...a: unknown[]): Array<{ id: string; count: string }>;
};
const pure = vm.createContext({});
vm.runInContext(`${src}\nthis.api = { holdersOf, liveJobs, scheduleSum, countText, holderHeard, untilText, treeRows };`, pure);
const api = (pure as unknown as { api: Api }).api;

type Node = { id: string; handler_module?: string; children: Node[] };
const node = (id: string, handler_module: string | undefined, children: Node[] = []): Node => (handler_module === undefined ? { id, children } : { id, handler_module, children });
const flush = async (): Promise<void> => {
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
  assert.deepEqual(Array.from(api.liveJobs(reply), (j) => (j as { job_id: number }).job_id), [1, 2]);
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

test("what re-reads a holder: its job and schedule events, never a progress line or a call's copy", () => {
  for (const t of ["job_started", "job_done"]) assert.equal(api.holderHeard("jobs", { type: t }), true, t);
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
  children: El[] = [];
  className = "";
  dataset: Record<string, string> = {};
  style = { setProperty() {} };
  hidden = false;
  scrollTop = 0;
  private text = "";
  parentNode: El | null = null;
  get textContent(): string {
    return this.text;
  }
  set textContent(v: string) {
    this.text = v;
    if (v === "") this.children = [];
  }
  set innerHTML(_v: string) {}
  appendChild(c: El): El {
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

function start(first: Node, chats: string[], holders: { jobs?: Record<string, unknown>; schedules?: Record<string, unknown> }, withPage = true) {
  let tree = first;
  let heard: (ev: unknown) => void = () => {};
  const ids: Record<string, El> = {};
  const byId = (id: string): El => {
    if (!ids[id]) {
      ids[id] = new El();
      ids[id].parentNode = new El();
    }
    return ids[id];
  };
  const reads: string[] = [];
  const ears: Record<string, Array<(ev: unknown) => void>> = {};
  const page = withPage
    ? {
        skin: "",
        jobs: (id: string) => (reads.push(`status ${id}`), Promise.resolve(holders.jobs?.[id] ?? { error: "no line", reason: "unauthorized" })),
        schedules: (id: string) => (reads.push(`list ${id}`), Promise.resolve(holders.schedules?.[id] ?? { error: "no line", reason: "unauthorized" })),
        watch: (id: string, fn: (ev: unknown) => void) => {
          (ears[id] ||= []).push(fn);
          return () => {
            ears[id] = (ears[id] || []).filter((f) => f !== fn);
          };
        },
      }
    : { skin: "" };
  const vctx = vm.createContext({ document: { createElement: () => new El() }, CSS: {}, setInterval, clearInterval });
  vm.runInContext(`${src}\nthis.mount = mount;`, vctx);
  const mount = (vctx as unknown as { mount(c: unknown): () => void }).mount;
  const unmount = mount({
    id: "agents",
    root: { appendChild() {}, getElementById: byId },
    body: new El(),
    page,
    agent: {
      call: (p: { type: string }) =>
        Promise.resolve(p.type === "tree" ? { id: tree.id, tree } : p.type === "chats" ? { tree: chats } : p.type === "inquiries" ? { inquiries: [] } : {}),
      reflect: () => Promise.resolve({}),
      on: (fn: (ev: unknown) => void) => ((heard = fn), () => {}),
    },
    bus: { on: () => () => {}, post: () => {} },
  });
  // each row's count as drawn now: {row id: its count}
  const shown = (): Record<string, string> => {
    const out: Record<string, string> = {};
    const walk = (e: El, row: string): void => {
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
    emit: async (id: string, ev: unknown) => {
      (ears[id] || []).forEach((fn) => fn(ev));
      await flush();
    },
    change: async (next: Node) => {
      tree = next;
      heard({ type: "tree_changed" });
      await flush();
    },
    unmount,
  };
}

const running = (id: number) => ({ job_id: id, status: "running", exit_code: null, started_at: 1, pty: false });

test("an exec agent with a running job shows the count; a second job adds to it; ended jobs leave", async () => {
  const jobs: Record<string, unknown> = { worker_exec: { jobs: [running(7)] } };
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
  const schedules: Record<string, unknown> = { cadencer: { schedules: [{ id: "s1", next_run: now + 290 }] } };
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
  const jobs: Record<string, unknown> = { worker_exec: { jobs: [running(1)] }, exec: { jobs: [running(2), running(3)] } };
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
