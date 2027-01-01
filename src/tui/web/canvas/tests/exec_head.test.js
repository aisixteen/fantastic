import { test } from "node:test";
import assert from "node:assert/strict";
import { ExecTermVM, cmdText, countText, headRows, jobHeard, jobOf, liveIds, mount, runText } from "../../../../lib/rust/crates/bundles/fantastic-exec-bridge/src/terminal_renderer.js";
import { fakeAgent, fakeClock, fakeKernel, fakePage, flush as settle } from "./testkit.js";

// THE EXEC AGENT'S HEAD (#1002): over the agent's terminal, its live pipe jobs, one line each (id,
// command, run time, state, last output line), read from the agent's own `status` and kept live by its
// own job events (`job_started`, `progress`, `job_done`). A PTY job is the terminal itself; an ended
// job leaves; no job, no head. #1100: `ExecTermVM` holds it; `mount` is the fake-DOM check of the view.

const api = { liveIds, jobOf, cmdText, runText, countText, headRows, jobHeard };

const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));
};

test("live ids: running and stopping pipe jobs; ended and PTY jobs are not lines of the head", () => {
  const reply = {
    jobs: [
      { job_id: 1, status: "running", pty: false },
      { job_id: 2, status: "stopping", pty: false },
      { job_id: 3, status: "done", pty: false },
      { job_id: 4, status: "stopped", pty: false },
      { job_id: 5, status: "running", pty: true },
    ],
  };
  assert.deepEqual(api.liveIds(reply), [1, 2]);
  assert.equal(api.liveIds({ error: "no line" }).length, 0);
});

test("a job's line: its command, run time and last output line", () => {
  assert.equal(api.cmdText("cargo", ["test", "-p", "x"]), "cargo test -p x");
  assert.equal(api.cmdText("ls", undefined), "ls");
  assert.equal(api.runText(42), "42s");
  assert.equal(api.runText(185), "3m");
  assert.equal(api.runText(3900), "1h 5m");
  assert.equal(api.runText(7200), "2h");
  assert.equal(api.runText(200000), "2d");
  assert.equal(api.countText(1), "1 job running");
  assert.equal(api.countText(2), "2 jobs running");
  assert.equal(api.countText(0), "no job running");
  const j = api.jobOf({ job_id: 7, status: "running", started_at: 100, command: "cargo", args: ["build"], last_line: "  Compiling\tfoo ", pty: false });
  assert.deepEqual(j, { id: 7, status: "running", started: 100, cmd: "cargo build", last: "Compiling foo" });
  assert.equal(api.jobOf({ job_id: 7, status: "done", pty: false }), null, "an ended job is no line");
  assert.equal(api.jobOf({ job_id: 7, status: "running", pty: true }), null, "the PTY job is the terminal");
  const rows = api.headRows({ 9: { id: 9, status: "stopping", started: 40, cmd: "b", last: "" }, 7: { id: 7, status: "running", started: null, cmd: "a", last: "x" } }, 100);
  assert.deepEqual(
    Array.from(rows, (r) => `${r.id}|${r.cmd}|${r.run}|${r.state}|${r.last}`),
    ["#7|a||running|x", "#9|b|1m|stopping|"],
  );
});

test("what the head hears: a job starting, an output line, a job ending; never a call's copy or a refusal", () => {
  assert.equal(api.jobHeard({ type: "job_started", job_id: 1 }), "read");
  assert.equal(api.jobHeard({ type: "progress", job_id: 1, line: "x" }), "line");
  assert.equal(api.jobHeard({ type: "job_done", job_id: 1 }), "end");
  assert.equal(api.jobHeard({ type: "status" }), "", "a copy of a status call");
  assert.equal(api.jobHeard({ type: "start", job_id: 1 }), "", "a copy of a start call");
  assert.equal(api.jobHeard({ type: "output", job_id: 1, data: "x" }), "", "PTY bytes");
  assert.equal(api.jobHeard({ type: "job_done", job_id: 1, error: "refused" }), "", "a refusal");
});

// A DOM element just deep enough for the head: children, text, class, hidden, title, remove.
class El {
  children = [];
  className = "";
  hidden = false;
  style = { at: {}, setProperty: (k, v) => (this.style.at[k] = v), removeProperty: (k) => delete this.style.at[k] };
  title = "";
  removed = false;
  text = "";
  get textContent() {
    return this.text;
  }
  set textContent(v) {
    this.text = v;
    if (v === "") this.children = [];
  }
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  remove() {
    this.removed = true;
  }
}

function start(table) {
  let heard = () => {};
  let heardOff = false;
  let termOff = 0;
  const calls = [];
  const body = new El();
  const ticks = [];
  // this file runs in its own process: the page's globals the head reads, stubbed for it
  globalThis.document = { createElement: () => new El() };
  globalThis.setInterval = (fn) => (ticks.push(fn), ticks.length);
  globalThis.clearInterval = () => {
    ticks.length = 0;
  };
  Date.now = () => 160_000;
  const unmount = mount({
    id: "box",
    root: { appendChild() {} },
    body,
    page: { terminal: () => () => termOff++ },
    agent: {
      call: (p) => {
        calls.push(p.job_id === undefined ? p.type : `${p.type} ${p.job_id}`);
        if (p.type !== "status") return Promise.resolve({ error: "nope" });
        if (p.job_id === undefined) return Promise.resolve({ jobs: Object.values(table).map((j) => ({ job_id: j["job_id"], status: j["status"], pty: j["pty"] })) });
        const j = table[p.job_id];
        return Promise.resolve(j ? { jobs: [j] } : { error: "no such job" });
      },
      on: (fn) => ((heard = fn), () => (heardOff = true)),
    },
  });
  const head = () => body.children.find((c) => c.className === "jobs-head");
  // the head as drawn now: its count line, then each job's spans joined by "|"; [] when hidden
  const shown = () => (head().hidden ? [] : head().children.map((c) => (c.children.length ? c.children.map((s) => s.textContent).join("|") : c.textContent)));
  return {
    shown,
    calls,
    head,
    room: () => body.style.at,
    tick: () => ticks.forEach((f) => f()),
    emit: async (ev) => {
      heard(ev);
      await flush();
    },
    unmount,
    ended: () => ({ heardOff, termOff, ticking: ticks.length }),
  };
}

const job = (id, extra = {}) => ({ job_id: id, status: "running", started_at: 100, command: "cargo", args: ["test"], last_line: "", pty: false, ...extra });

test("the head lists the agent's live pipe jobs, follows their lines and drops them as they end", async () => {
  const table = { 1: job(1, { status: "running", pty: true }), 7: job(7, { last_line: "Compiling a" }) };
  const h = start(table);
  await flush();
  assert.deepEqual(h.shown(), ["1 job running", "#7|cargo test|1m|running|Compiling a"], "the PTY job is not a line");
  assert.deepEqual(h.calls, ["status", "status 7"]);

  table[8] = job(8, { command: "npm", args: ["run", "build"], started_at: 150 });
  await h.emit({ type: "job_started", job_id: 8, command: "npm", args: ["run", "build"] });
  assert.deepEqual(h.shown(), ["2 jobs running", "#7|cargo test|1m|running|Compiling a", "#8|npm run build|10s|running|"]);

  const reads = h.calls.length;
  await h.emit({ type: "progress", job_id: 8, n: 1, line: "built", stream: "stdout" });
  assert.equal(h.calls.length, reads, "an output line reads nothing");
  assert.deepEqual(h.shown()[2], "#8|npm run build|10s|running|built");

  await h.emit({ type: "status" });
  assert.equal(h.shown().length, 3, "a copy of a call changes nothing");

  delete table[7];
  await h.emit({ type: "job_done", job_id: 7, exit_code: 0, ok: true, lines: 3, last_line: "ok" });
  assert.deepEqual(h.shown(), ["1 job running", "#8|npm run build|10s|running|built"]);
  delete table[8];
  await h.emit({ type: "job_done", job_id: 8, exit_code: 1, ok: false, lines: 1, last_line: "built" });
  assert.deepEqual(h.shown(), ["no job running"]);

  h.unmount();
  assert.deepEqual(h.ended(), { heardOff: true, termOff: 1, ticking: 0 }, "unmount ends the terminal, the events and the clock");
  assert.equal(h.head().removed, true);
});

test("a job that ends before its snap arrives never comes back", async () => {
  const table = {};
  const h = start(table);
  await flush();
  assert.deepEqual(h.shown(), ["no job running"]);
  table[3] = job(3);
  // the start and the end are heard before the snap read lands
  h.emit({ type: "job_started", job_id: 3 });
  await h.emit({ type: "job_done", job_id: 3, exit_code: 0, ok: true });
  assert.deepEqual(h.shown(), ["no job running"]);
  h.unmount();
});

test("an agent with no job says so over a terminal that starts under its lines, and the clock draws nothing new (#1506)", async () => {
  const table = {};
  const h = start(table);
  await flush();
  assert.deepEqual(h.shown(), ["no job running"]);
  h.tick();
  assert.deepEqual(h.shown(), ["no job running"], "the clock draws nothing with no job");
  assert.deepEqual(h.room(), { "--term-top": "min(45%, 27px)" });
  for (const job_id of [3, 4]) {
    table[job_id] = job(job_id);
    await h.emit({ type: "job_started", job_id });
  }
  assert.equal(h.shown()[0], "2 jobs running");
  assert.deepEqual(h.room(), { "--term-top": "min(45%, 61px)" }, "a line more for each job");
  for (const job_id of [3, 4]) await h.emit({ type: "job_done", job_id, exit_code: 0, ok: true });
  assert.deepEqual(h.room(), { "--term-top": "min(45%, 27px)" });
  h.unmount();
  assert.deepEqual(h.room(), {});
});

// THE VIEW-MODEL ALONE, on the test kit's fakes: no DOM.

const makeVM = (replies, later = null) => {
  const kernel = fakeKernel({ replies });
  const clock = fakeClock(160_000);
  const vm = new ExecTermVM({ agent: fakeAgent(kernel, "box"), clock, later });
  return { kernel, clock, vm };
};

test("the rows follow the agent's table, its job events and the clock", async () => {
  const table = { 7: job(7, { last_line: "Compiling a" }) };
  const { kernel, clock, vm } = makeVM({
    status: (_t, p) => (p.job_id === undefined ? { jobs: [{ job_id: 7, status: "running", pty: false }] } : { jobs: [table[p.job_id]] }),
  });
  await settle();
  assert.deepEqual(vm.rows.value, [{ id: "#7", cmd: "cargo test", run: "1m", state: "running", last: "Compiling a" }]);
  kernel.emit("box", { type: "progress", job_id: 7, line: "  built\tit " });
  assert.equal(vm.rows.value[0].last, "built it");
  clock.tick(1000);
  assert.equal(vm.rows.value[0].run, "1m");
  clock.tick(60_000);
  assert.equal(vm.rows.value[0].run, "2m");
  kernel.emit("box", { type: "job_done", job_id: 7 });
  assert.deepEqual(vm.rows.value, []);
});

test("output lines are drawn once per frame when the page has frames", async () => {
  const frames = [];
  const { kernel, vm } = makeVM({ status: (_t, p) => (p.job_id === undefined ? { jobs: [{ job_id: 7, status: "running", pty: false }] } : { jobs: [job(7)] }) }, (fn) => frames.push(fn));
  await settle();
  kernel.emit("box", { type: "progress", job_id: 7, line: "one" });
  kernel.emit("box", { type: "progress", job_id: 7, line: "two" });
  assert.equal(frames.length, 1);
  assert.equal(vm.rows.value[0].last, "");
  frames[0]();
  assert.equal(vm.rows.value[0].last, "two");
});

test("disposing ends the watch and the clock; a reply that lands after it changes nothing", async () => {
  const { kernel, clock, vm } = makeVM({});
  assert.equal(kernel.watching("box"), 1);
  assert.equal(clock.pending(), 1);
  vm.dispose();
  assert.equal(kernel.watching("box"), 0);
  assert.equal(clock.pending(), 0);
  kernel.resolve("status", { jobs: [{ job_id: 1, status: "running", pty: false }] });
  await settle();
  assert.deepEqual(vm.rows.value, []);
});

test("the page's socket came back: the job table is read again", async () => {
  const kernel = fakeKernel({ replies: { status: { jobs: [] } } });
  const page = fakePage();
  const vm = new ExecTermVM({ agent: fakeAgent(kernel, "x"), clock: fakeClock(0), page });
  await settle();
  page.reconnect();
  await settle();
  assert.equal(kernel.sent("x", "status").length, 2);
  vm.dispose();
  assert.equal(page.listening(), 0);
});
