import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE EXEC AGENT'S HEAD (#1002): over the agent's terminal, its live pipe jobs, one line each (id,
// command, run time, state, last output line), read from the agent's own `status` and kept live by its
// own job events (`job_started`, `progress`, `job_done`). A PTY job is the terminal itself; an ended
// job leaves; no job, no head.

const JS = fileURLToPath(new URL("../../../../lib/rust/crates/bundles/fantastic-exec-bridge/src/terminal_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

type Row = { id: string; cmd: string; run: string; state: string; last: string };
type Api = {
  liveIds(reply: unknown): number[];
  jobOf(snap: unknown): { id: number; cmd: string; last: string; started: number | null } | null;
  cmdText(c: unknown, a: unknown): string;
  runText(s: number): string;
  countText(n: number): string;
  headRows(jobs: unknown, now: number): Row[];
  jobHeard(ev: unknown): string;
};
const pure = vm.createContext({});
vm.runInContext(`${src}\nthis.api = { liveIds, jobOf, cmdText, runText, countText, headRows, jobHeard };`, pure);
const api = (pure as unknown as { api: Api }).api;

const flush = async (): Promise<void> => {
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
  assert.deepEqual(Array.from(api.liveIds(reply)), [1, 2]);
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
  assert.equal(api.countText(1), "1 job");
  assert.equal(api.countText(2), "2 jobs");
  const j = api.jobOf({ job_id: 7, status: "running", started_at: 100, command: "cargo", args: ["build"], last_line: "  Compiling\tfoo ", pty: false });
  assert.deepEqual({ ...j }, { id: 7, status: "running", started: 100, cmd: "cargo build", last: "Compiling foo" });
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
  children: El[] = [];
  className = "";
  hidden = false;
  title = "";
  removed = false;
  private text = "";
  get textContent(): string {
    return this.text;
  }
  set textContent(v: string) {
    this.text = v;
    if (v === "") this.children = [];
  }
  appendChild(c: El): El {
    this.children.push(c);
    return c;
  }
  remove(): void {
    this.removed = true;
  }
}

function start(table: Record<number, Record<string, unknown>>) {
  let heard: (ev: unknown) => void = () => {};
  let heardOff = false;
  let termOff = 0;
  const calls: string[] = [];
  const body = new El();
  const ticks: Array<() => void> = [];
  const vctx = vm.createContext({
    document: { createElement: () => new El() },
    setInterval: (fn: () => void) => (ticks.push(fn), ticks.length),
    clearInterval: () => {
      ticks.length = 0;
    },
    Date: { now: () => 160_000 },
  });
  vm.runInContext(`${src}\nthis.mount = mount;`, vctx);
  const mount = (vctx as unknown as { mount(c: unknown): () => void }).mount;
  const unmount = mount({
    id: "worker_exec",
    root: { appendChild() {} },
    body,
    page: { terminal: () => () => termOff++ },
    agent: {
      call: (p: { type: string; job_id?: number }) => {
        calls.push(p.job_id === undefined ? p.type : `${p.type} ${p.job_id}`);
        if (p.type !== "status") return Promise.resolve({ error: "nope" });
        if (p.job_id === undefined) return Promise.resolve({ jobs: Object.values(table).map((j) => ({ job_id: j["job_id"], status: j["status"], pty: j["pty"] })) });
        const j = table[p.job_id];
        return Promise.resolve(j ? { jobs: [j] } : { error: "no such job" });
      },
      on: (fn: (ev: unknown) => void) => ((heard = fn), () => (heardOff = true)),
    },
  });
  const head = (): El => body.children.find((c) => c.className === "jobs-head")!;
  // the head as drawn now: its count line, then each job's spans joined by "|"; [] when hidden
  const shown = (): string[] => (head().hidden ? [] : head().children.map((c) => (c.children.length ? c.children.map((s) => s.textContent).join("|") : c.textContent)));
  return {
    shown,
    calls,
    head,
    tick: () => ticks.forEach((f) => f()),
    emit: async (ev: unknown) => {
      heard(ev);
      await flush();
    },
    unmount,
    ended: () => ({ heardOff, termOff, ticking: ticks.length }),
  };
}

const job = (id: number, extra: Record<string, unknown> = {}) => ({ job_id: id, status: "running", started_at: 100, command: "cargo", args: ["test"], last_line: "", pty: false, ...extra });

test("the head lists the agent's live pipe jobs, follows their lines and drops them as they end", async () => {
  const table: Record<number, Record<string, unknown>> = { 1: job(1, { status: "running", pty: true }), 7: job(7, { last_line: "Compiling a" }) };
  const h = start(table);
  await flush();
  assert.deepEqual(h.shown(), ["1 job", "#7|cargo test|1m|running|Compiling a"], "the PTY job is not a line");
  assert.deepEqual(h.calls, ["status", "status 7"]);

  table[8] = job(8, { command: "npm", args: ["run", "build"], started_at: 150 });
  await h.emit({ type: "job_started", job_id: 8, command: "npm", args: ["run", "build"] });
  assert.deepEqual(h.shown(), ["2 jobs", "#7|cargo test|1m|running|Compiling a", "#8|npm run build|10s|running|"]);

  const reads = h.calls.length;
  await h.emit({ type: "progress", job_id: 8, n: 1, line: "built", stream: "stdout" });
  assert.equal(h.calls.length, reads, "an output line reads nothing");
  assert.deepEqual(h.shown()[2], "#8|npm run build|10s|running|built");

  await h.emit({ type: "status" });
  assert.equal(h.shown().length, 3, "a copy of a call changes nothing");

  delete table[7];
  await h.emit({ type: "job_done", job_id: 7, exit_code: 0, ok: true, lines: 3, last_line: "ok" });
  assert.deepEqual(h.shown(), ["1 job", "#8|npm run build|10s|running|built"]);
  delete table[8];
  await h.emit({ type: "job_done", job_id: 8, exit_code: 1, ok: false, lines: 1, last_line: "built" });
  assert.deepEqual(h.shown(), [], "no job: no head");
  assert.equal(h.head().hidden, true);

  h.unmount();
  assert.deepEqual(h.ended(), { heardOff: true, termOff: 1, ticking: 0 }, "unmount ends the terminal, the events and the clock");
  assert.equal(h.head().removed, true);
});

test("a job that ends before its snap arrives never comes back", async () => {
  const table: Record<number, Record<string, unknown>> = {};
  const h = start(table);
  await flush();
  assert.deepEqual(h.shown(), []);
  table[3] = job(3);
  // the start and the end are heard before the snap read lands
  h.emit({ type: "job_started", job_id: 3 });
  await h.emit({ type: "job_done", job_id: 3, exit_code: 0, ok: true });
  assert.deepEqual(h.shown(), []);
  h.unmount();
});

test("an agent with no job has no head, and the clock draws none", async () => {
  const h = start({});
  await flush();
  assert.deepEqual(h.shown(), []);
  h.tick();
  assert.deepEqual(h.shown(), [], "the clock draws nothing with no job");
  h.unmount();
});
