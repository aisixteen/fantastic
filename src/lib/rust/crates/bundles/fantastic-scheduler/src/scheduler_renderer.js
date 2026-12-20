// scheduler's renderer (`export function mount(ctx)`): the jobs, their next run, target,
// verb and last result. Read-only. It reads by its own verbs (`list`, `history`) and reads
// again on a run and on every change to the schedules.
// MVVM (#1100): `SchedulerVM` holds the last `list` and `history` replies and the clock's
// reading at the time they landed; its rows are drawn as TEXT; ⟳ is the `read` command.
import { ViewModel, batch, computed, signal, view } from "@fantastic/client/vm.js";

const RO_CSS = `
.ro-view { padding: 10px 14px; height: 100%; overflow: auto; box-sizing: border-box;
  font: 12px/1.5 var(--fc-font-family-mono); color: var(--fc-color-text-cool); }
.ro-view .bar { display: flex; justify-content: flex-end; margin-bottom: 4px; }
.ro-view button { background: transparent; border: 1px solid color-mix(in srgb, var(--fc-color-accent-base) 40%, transparent); color: var(--fc-color-accent-base); border-radius: var(--fc-radius-control); font: inherit; cursor: pointer; padding: 0 6px; }
.ro-view .ctl { display: flex; gap: 6px; margin: 4px 0 8px; }
.ro-view input { flex: 1; background: color-mix(in srgb, var(--fc-color-shade) 30%, transparent); border: 1px solid color-mix(in srgb, var(--fc-color-accent-base) 35%, transparent); color: var(--fc-color-text-bright); font: inherit; padding: 3px 6px; border-radius: var(--fc-radius-control); }
.ro-view .head { margin: 10px 0 4px; font-size: 11px; letter-spacing: .1em; color: color-mix(in srgb, var(--fc-color-text-cool) 50%, transparent); }
.ro-view .line { color: var(--fc-color-text-bright); white-space: pre-wrap; word-break: break-word; }
.ro-view .dim { color: color-mix(in srgb, var(--fc-color-text-cool) 55%, transparent); white-space: pre-wrap; word-break: break-word; }
.ro-view .err { color: var(--fc-color-status-error); white-space: pre-wrap; }
`;

const asDict = (v) => (v !== null && typeof v === "object" && !Array.isArray(v) ? v : null);
const asList = (v) => (Array.isArray(v) ? v : []);
const str = (v, k) => {
  const d = asDict(v);
  const x = d === null ? undefined : d[k];
  return typeof x === "string" ? x : "";
};
const num = (v, k) => {
  const d = asDict(v);
  const x = d === null ? undefined : d[k];
  return typeof x === "number" && Number.isFinite(x) ? x : null;
};
const head = (text) => ({ kind: "head", text });
const line = (text, depth = 0) => ({ kind: "line", text, depth });
const dim = (text, depth = 0) => ({ kind: "dim", text, depth });
const err = (text) => ({ kind: "err", text });

/** The text of a refusal reply (`{error}`), or null. */
function refusalOf(reply) {
  const d = asDict(reply);
  if (d === null || d.error === undefined || d.error === null) return null;
  const e = typeof d.error === "string" ? d.error : JSON.stringify(d.error);
  return typeof d.message === "string" ? `${e}: ${d.message}` : e;
}

/** One line of any value, cut to `n` characters. */
function brief(v, n) {
  const s = (typeof v === "string" ? v : JSON.stringify(v) ?? "").replace(/\n/g, " ");
  return s.length > n ? `${s.slice(0, n)}…` : s;
}

// THE MODEL: one row per job, and its last result from the newest history event
export function schedulerState(list, history) {
  const jobs = asList(asDict(list)?.schedules).map((s) => ({
    id: str(s, "id"),
    target: str(s, "target"),
    verb: str(asDict(s)?.payload, "type"),
    every: num(s, "interval_seconds") ?? 0,
    nextRun: num(s, "next_run"),
    paused: asDict(s)?.paused === true,
    runCount: num(s, "run_count") ?? 0,
  }));
  const fires = asList(asDict(history)?.history).map((e) => {
    const d = asDict(e) ?? {};
    return {
      scheduleId: str(d, "schedule_id"),
      ts: num(d, "ts") ?? 0,
      result: d.result === null || d.result === undefined ? "" : brief(d.result, 60),
      error: d.error === null || d.error === undefined ? null : brief(d.error, 80),
    };
  });
  return { jobs, history: fires, refusal: refusalOf(list) ?? refusalOf(history) };
}

/** "in 42s", or "due". */
export function nextText(next, now) {
  if (next === null) return "-";
  return next > now ? `in ${Math.ceil(next - now)}s` : "due";
}

/** The newest fire of a schedule: the latest `ts`, the later entry on a tie. */
export function lastFire(history, id) {
  let best = null;
  for (const f of history) if (f.scheduleId === id && (best === null || f.ts >= best.ts)) best = f;
  return best;
}

export function schedulerRows(s, now) {
  const out = [];
  if (s.refusal !== null) out.push(err(`refused: ${s.refusal}`));
  out.push(head(`JOBS · ${s.jobs.length}`));
  if (s.jobs.length === 0) out.push(dim("nothing scheduled", 1));
  for (const j of s.jobs) {
    out.push(line(`${j.id}  ${j.target} · ${j.verb}  every ${j.every}s  next ${nextText(j.nextRun, now)}  runs ${j.runCount}${j.paused ? "  PAUSED" : ""}`, 1));
    const f = lastFire(s.history, j.id);
    out.push(f === null ? dim("last: no runs yet", 2) : f.error !== null ? err(`last: ERROR ${f.error}`) : dim(`last: ok ${f.result}`, 2));
  }
  return out;
}

/** A run (`schedule_fired`, with its result) and every change to the schedules. */
const EVENTS = new Set(["schedule_fired", "scheduled", "unscheduled", "paused", "resumed"]);

//   inputs     data ({list, history}: the last replies), now (seconds, read when they landed)
//   outputs    rows (`schedulerRows` of `schedulerState`)
//   commands   read()
//   services   agent (ctx.agent: call, on), clock (now() in ms), page (ctx.page: onReconnect)
export class SchedulerVM extends ViewModel {
  data = signal(undefined);
  now = signal(0);
  rows = computed(() => (this.data.value === undefined ? [] : schedulerRows(schedulerState(this.data.value.list, this.data.value.history), this.now.value)));
  #latest = 0;

  constructor({ agent, clock = Date, page = {} }) {
    super();
    this.agent = agent;
    this.clock = clock;
    this.own(
      agent.on((ev) => {
        if (EVENTS.has(String(asDict(ev)?.type))) void this.read();
      }),
    );
    // the page's socket came back: what changed meanwhile is read
    if (typeof page.onReconnect === "function") this.own(page.onReconnect(() => void this.read()));
    void this.read();
  }

  /** `list` and `history` again. Reads may overlap (an event, a click): only the newest lands. */
  read() {
    const mine = ++this.#latest;
    const call = (p) => this.agent.call(p).catch((e) => ({ error: String(e && e.message ? e.message : e) }));
    return Promise.all([call({ type: "list" }), call({ type: "history", limit: 20 })]).then(([list, history]) => {
      if (mine !== this.#latest || this.disposed) return;
      batch(() => {
        this.now.value = this.clock.now() / 1000;
        this.data.value = { list, history };
      });
    });
  }
}

/** The view: each row as a text div of its kind, indented by its depth. */
export function render(body, vm) {
  body.replaceChildren();
  for (const r of vm.rows.value) {
    const e = document.createElement("div");
    e.className = r.kind;
    e.textContent = `${"  ".repeat(r.depth ?? 0)}${r.text}`;
    body.appendChild(e);
  }
}

export function mount(ctx) {
  const el = (tag, cls, t = "") => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (t) e.textContent = t;
    return e;
  };
  const style = el("style");
  style.textContent = RO_CSS;
  ctx.root.appendChild(style);
  const root = el("div", "ro-view scheduler");
  ctx.body.appendChild(root);
  const bar = el("div", "bar");
  const again = el("button", "refresh", "⟳ refresh");
  again.title = "read it again";
  bar.appendChild(again);
  const body = el("div", "body");
  root.append(bar, el("div", "ctl"), body);
  const vm = new SchedulerVM({ agent: ctx.agent, page: ctx.page });
  again.addEventListener("click", () => void vm.read());
  const off = view(body, vm, render);
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}
