import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE SCHEDULER RENDERER: it reads `list` and `history` through its own page routes, and a
// change the scheduler publishes (`scheduled`, `schedule_fired`, `unscheduled`) reads them again
// by itself. Scheduling, a fire and an unschedule have no page route, so the live redraw is
// held here, not in the canvas e2e.

const JS = fileURLToPath(new URL("../../../../lib/rust/crates/bundles/fantastic-scheduler/src/scheduler_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

class El {
  children: El[] = [];
  attrs: Record<string, string> = {};
  className = "";
  textContent = "";
  appendChild(c: El): El {
    this.children.push(c);
    return c;
  }
  append(...cs: El[]): void {
    this.children.push(...cs);
  }
  replaceChildren(): void {
    this.children = [];
  }
  remove(): void {}
  setAttribute(k: string, v: string): void {
    this.attrs[k] = v;
  }
  addEventListener(): void {}
}
const find = (el: El, cls: string): El | undefined => {
  if (el.className.split(" ").includes(cls)) return el;
  for (const c of el.children) {
    const f = find(c, cls);
    if (f) return f;
  }
  return undefined;
};
const texts = (el: El): string[] => el.children.map((c) => c.textContent);
const settle = () => new Promise((r) => setTimeout(r, 0));

test("a job, its run and its removal the scheduler publishes are drawn by themselves", async () => {
  const ctx = vm.createContext({ document: { createElement: () => new El() }, Date });
  vm.runInContext(`${src}\nthis.mount = mount;`, ctx);
  const mount = (ctx as unknown as { mount(c: unknown): () => void }).mount;
  let schedules: unknown[] = [];
  let history: unknown[] = [];
  let listener: ((ev: unknown) => void) | null = null;
  const body = new El();
  const unmount = mount({
    root: new El(),
    body,
    agent: {
      call: async (p: { type: string }) => (p.type === "list" ? { schedules: schedules.slice() } : p.type === "history" ? { history: history.slice() } : {}),
      on: (fn: (ev: unknown) => void) => {
        listener = fn;
        return () => (listener = null);
      },
    },
  });
  await settle();
  const view = find(body, "body")!;
  assert.deepEqual(texts(view), ["JOBS · 0", "  nothing scheduled"]);
  const next = Date.now() / 1000 + 3600;
  schedules = [{ id: "s1", target: "t", payload: { type: "reflect" }, interval_seconds: 3600, next_run: next, run_count: 0 }];
  listener!({ type: "scheduled" });
  await settle();
  assert.match(texts(view)[1]!, /^  s1  t · reflect  every 3600s  next in \d+s  runs 0$/);
  assert.equal(texts(view)[2], "    last: no runs yet");
  schedules = [{ id: "s1", target: "t", payload: { type: "reflect" }, interval_seconds: 3600, next_run: next, run_count: 1 }];
  history = [{ schedule_id: "s1", ts: 1, result: { id: "t" } }];
  listener!({ type: "schedule_fired" });
  await settle();
  assert.match(texts(view)[1]!, /runs 1$/);
  assert.match(texts(view)[2]!, /^    last: ok /);
  schedules = [];
  listener!({ type: "unscheduled" });
  await settle();
  assert.deepEqual(texts(view), ["JOBS · 0", "  nothing scheduled"]);
  unmount();
  assert.equal(listener, null);
});
