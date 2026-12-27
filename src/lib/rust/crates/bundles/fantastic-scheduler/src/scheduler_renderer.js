// scheduler's renderer (`export function mount(ctx)`): the jobs, their next run, target,
// verb and last result. It reads by its own verbs (`list`, `history`) and reads
// again on a run and on every change to the schedules.
// MVVM (#1100): `SchedulerVM` holds the last `list` and `history` replies and the clock's
// reading at the time they landed; its rows are drawn as TEXT; ⟳ is the `read` command.
// A JOB'S CONTROLS (team #447): Pause or Resume, and Delete, which asks Yes / No in the row
// before it calls. Each is the scheduler's own verb (`pause`, `resume`, `unschedule`) on that
// schedule, and is drawn only when the page may call that verb: the verbs `ctx.reflect` lists.
import { ViewModel, batch, computed, signal, view } from "@fantastic/client/vm.js";

const RO_CSS = `
.ro-view { padding: 10px 14px; height: 100%; overflow: auto; box-sizing: border-box;
  font: 12px/1.5 var(--fc-font-family-mono); color: var(--fc-color-text-cool); }
.ro-view .bar { display: flex; justify-content: flex-end; margin-bottom: 4px; }
.ro-view button { background: transparent; border: 1px solid color-mix(in srgb, var(--fc-color-accent-base) 40%, transparent); color: var(--fc-color-accent-base); border-radius: var(--fc-radius-control); font: inherit; cursor: pointer; padding: 0 6px; }
.ro-view .ctl { display: flex; gap: 6px; margin: 4px 0 8px; }
.ro-view .acts { margin-left: 10px; display: inline-flex; gap: 6px; align-items: baseline; white-space: nowrap; }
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

/** The verbs a reflect reply lists: the ones its reader may call. */
export function verbsOf(reflect) {
  const v = asDict(asDict(reflect)?.verbs);
  return new Set(v === null ? [] : Object.keys(v));
}

/** A job's controls. While its delete waits for an answer: the question, Yes and No. Otherwise
 *  Pause on a running job or Resume on a paused one, then Delete; each only when its verb is in
 *  `may`. */
export function jobActs(job, may, asking) {
  if (asking === job.id) return [{ act: "ask", label: "Delete this schedule?" }, { act: "yes", label: "Yes" }, { act: "no", label: "No" }];
  const out = [];
  if (!job.paused && may.has("pause")) out.push({ act: "pause", label: "Pause" });
  if (job.paused && may.has("resume")) out.push({ act: "resume", label: "Resume" });
  if (may.has("unschedule")) out.push({ act: "delete", label: "Delete" });
  return out;
}

//   ui   {may: the verbs the page may call, asking: the job whose delete waits for an answer,
//         refused: the last command's refusal}
export function schedulerRows(s, now, ui = {}) {
  const may = ui.may ?? new Set();
  const out = [];
  if (s.refusal !== null) out.push(err(`refused: ${s.refusal}`));
  if (typeof ui.refused === "string") out.push(err(`refused: ${ui.refused}`));
  out.push(head(`JOBS · ${s.jobs.length}`));
  if (s.jobs.length === 0) out.push(dim("nothing scheduled", 1));
  for (const j of s.jobs) {
    const row = line(`${j.id}  ${j.target} · ${j.verb}  every ${j.every}s  next ${nextText(j.nextRun, now)}  runs ${j.runCount}${j.paused ? "  PAUSED" : ""}`, 1);
    const acts = jobActs(j, may, ui.asking ?? null);
    if (acts.length > 0) Object.assign(row, { job: j.id, acts });
    out.push(row);
    const f = lastFire(s.history, j.id);
    out.push(f === null ? dim("last: no runs yet", 2) : f.error !== null ? err(`last: ERROR ${f.error}`) : dim(`last: ok ${f.result}`, 2));
  }
  return out;
}

/** A run (`schedule_fired`, with its result) and every change to the schedules. */
const EVENTS = new Set(["schedule_fired", "scheduled", "unscheduled", "paused", "resumed"]);

//   inputs     data ({list, history}: the last replies), now (seconds, read when they landed)
//              may (the verbs the page may call here), asking (the job whose delete waits for
//              Yes / No, or null), refused (the last command's refusal, or null)
//   outputs    rows (`schedulerRows` of `schedulerState`)
//   commands   read(), act(job, act): pause, resume, delete (asks), yes, no
//   services   agent (ctx.agent: call, on), clock (now() in ms), page (ctx.page: onReconnect),
//              reflect (ctx.reflect: its `verbs` are the ones the page may call)
export class SchedulerVM extends ViewModel {
  data = signal(undefined);
  now = signal(0);
  asking = signal(null);
  refused = signal(null);
  rows = computed(() =>
    this.data.value === undefined
      ? []
      : schedulerRows(schedulerState(this.data.value.list, this.data.value.history), this.now.value, { may: this.may, asking: this.asking.value, refused: this.refused.value }),
  );
  #latest = 0;

  constructor({ agent, clock = Date, page = {}, reflect = null }) {
    super();
    this.agent = agent;
    this.clock = clock;
    this.may = verbsOf(reflect);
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

  /** A control of job `job` was pressed. `delete` only asks; `yes` sends the `unschedule`, `no`
   *  drops the question. `pause` and `resume` send their verb at once. A refusal is kept and
   *  shown; the schedules are read again after every call. */
  act(job, act) {
    if (act === "delete") return void (this.asking.value = job);
    if (act === "no") return void (this.asking.value = null);
    const verb = act === "yes" ? "unschedule" : act;
    if (verb !== "unschedule" && verb !== "pause" && verb !== "resume") return undefined;
    if (!this.may.has(verb)) return undefined;
    this.asking.value = null;
    return this.agent
      .call({ type: verb, schedule_id: job })
      .catch((e) => ({ error: String(e && e.message ? e.message : e) }))
      .then((reply) => {
        if (this.disposed) return undefined;
        this.refused.value = refusalOf(reply);
        return this.read();
      });
  }
}

/** The view: each row as a text div of its kind, indented by its depth; a job's controls after
 *  its text, in the row. */
export function render(body, vm) {
  body.replaceChildren();
  for (const r of vm.rows.value) {
    const e = document.createElement("div");
    e.className = r.kind;
    e.textContent = `${"  ".repeat(r.depth ?? 0)}${r.text}`;
    if (Array.isArray(r.acts)) {
      const acts = document.createElement("span");
      acts.className = "acts";
      for (const a of r.acts) {
        const b = document.createElement(a.act === "ask" ? "span" : "button");
        b.className = `act-${a.act}`;
        b.textContent = a.label;
        if (a.act !== "ask") b.addEventListener("click", () => void vm.act(r.job, a.act));
        acts.appendChild(b);
      }
      e.appendChild(acts);
    }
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
  const vm = new SchedulerVM({ agent: ctx.agent, page: ctx.page, reflect: ctx.reflect });
  again.addEventListener("click", () => void vm.read());
  const off = view(body, vm, render);
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}
