import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

// exec_bridge's renderer: the page's own terminal (xterm in ctx.root, the shared WebGL
// atlas), driving this agent by its own verbs (start, write, ack, resize, status,
// output, paste_image, interrupt). The page's terminal service (`ctx.page.terminal`, the ONE
// terminal view-model and atlas) is the whole drawing, but
// for THE AGENT'S HEAD (#1002): a strip over the terminal's top with the agent's live pipe
// jobs, one line each (the job's id, its command, how long it has run, its state, its last
// output line). MVVM (#1100): `ExecTermVM` holds the head. It reads the agent's own `status`
// and is kept live by the agent's own job events (`ctx.agent.on`: `job_started`, `progress`,
// `job_done`); an ended job leaves. A PTY job is the terminal itself, not a line of the head.
// The count is always there, "no job running" too, and the terminal starts under the whole head, however
// many jobs it lists: it is as high as its lines, up to HEAD_MAX of the view, then it scrolls.

const HEAD_MAX = "45%";
const LINE = 17; // px, a line of the head
// the room the head takes with `n` jobs: the count and a line each, 4 + 5 around them and the border
export function headRoom(n) { return `min(${HEAD_MAX}, ${10 + LINE * (n + 1)}px)`; }
const HEAD_CSS = `
.jobs-head{position:absolute;top:0;left:0;right:0;z-index:5;max-height:${HEAD_MAX};overflow-y:auto;box-sizing:border-box;padding:4px 10px 5px;background:var(--fc-color-surface-raised);border-bottom:1px solid var(--fc-color-line-button);font:11px/${LINE}px var(--fc-font-family-mono);color:var(--fc-color-text-primary)}
.jobs-head[hidden]{display:none}
.jobs-head .n{font-weight:600;color:var(--fc-color-text-muted)}
.jobs-head .j{display:flex;align-items:baseline;gap:8px;min-width:0;white-space:nowrap}
.jobs-head .id,.jobs-head .run{flex:none;color:var(--fc-color-text-muted)}
.jobs-head .cmd{flex:0 1 auto;min-width:0;overflow:hidden;text-overflow:ellipsis}
.jobs-head .st{flex:none;color:var(--fc-color-status-ok)}
.jobs-head .st.stopping{color:var(--fc-color-status-warn)}
.jobs-head .last{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis;color:var(--fc-color-text-subtle)}
`;

// what the head shows: a reply or an event to a line (pure)
// a live pipe job of the agent: running or stopping (an ended job leaves), not a PTY job
const LIVE = { running: true, stopping: true };
export function isLive(j) {
  return !!j && typeof j === "object" && j.pty !== true && Object.prototype.hasOwnProperty.call(LIVE, j.status);
}
// the ids of the live pipe jobs in a short `status` reply (`{jobs: [{job_id, status, pty, ...}]}`)
export function liveIds(reply) {
  var jobs = reply && Array.isArray(reply.jobs) ? reply.jobs : [];
  return jobs.filter(function (j) { return isLive(j) && typeof j.job_id === "number"; }).map(function (j) { return j.job_id; });
}
export function oneLine(t) { return String(t == null ? "" : t).replace(/\s+/g, " ").trim(); }
// the command line a job runs: its command and its args, space-joined
export function cmdText(command, args) {
  return [command].concat(Array.isArray(args) ? args : []).filter(function (x) { return typeof x === "string" && x !== ""; }).join(" ");
}
// one job as the head keeps it, from a full `status {job_id}` snap; null when it is no live pipe job
export function jobOf(snap) {
  if (!isLive(snap) || typeof snap.job_id !== "number") return null;
  return {
    id: snap.job_id,
    status: snap.status,
    started: typeof snap.started_at === "number" ? snap.started_at : null,
    cmd: cmdText(snap.command, snap.args),
    last: typeof snap.last_line === "string" ? oneLine(snap.last_line) : ""
  };
}
// how long a job has run, `secs` seconds: "42s", "3m", "1h 5m", "2d"
export function runText(secs) {
  var s = Math.max(0, Math.floor(secs));
  if (s < 60) return s + "s";
  if (s < 3600) return Math.floor(s / 60) + "m";
  if (s < 86400) {
    var m = Math.floor((s % 3600) / 60);
    return Math.floor(s / 3600) + "h" + (m ? " " + m + "m" : "");
  }
  return Math.floor(s / 86400) + "d";
}
// "no job running", "1 job running", "2 jobs running"
export function countText(n) { return (n || "no") + (n === 1 || !n ? " job" : " jobs") + " running"; }
// the head's lines at `now` (epoch seconds), oldest job first: {id: "#7", cmd, run, state, last}
export function headRows(jobs, now) {
  return Object.keys(jobs).map(function (k) { return jobs[k]; }).sort(function (a, b) { return a.id - b.id; }).map(function (j) {
    return { id: "#" + j.id, cmd: j.cmd, run: j.started === null ? "" : runText(now - j.started), state: j.status, last: j.last };
  });
}
// what a job event asks of the head: "read" (a job started: read its snap), "line" (a job wrote an
// output line), "end" (a job ended), or "" (nothing: a copy of a call made to the agent, a refusal)
export function jobHeard(ev) {
  if (!ev || typeof ev !== "object" || typeof ev.error === "string" || typeof ev.job_id !== "number") return "";
  if (ev.type === "job_started") return "read";
  if (ev.type === "progress") return typeof ev.line === "string" ? "line" : "";
  if (ev.type === "job_done") return "end";
  return "";
}

//   inputs     jobs ({id: job}: the live pipe jobs the head keeps), now (epoch seconds, moved by
//              the clock while a job is held)
//   outputs    rows (`headRows`: the head's lines, oldest job first), known (the job table was read)
//   commands   readAll(), readOne(id), heard(event), tick()
//   services   agent (ctx.agent: call, on), clock ({now, setInterval, clearInterval}), later
//              (optional: coalesces the output lines to one draw per frame), page (ctx.page:
//              onReconnect)
export class ExecTermVM extends ViewModel {
  jobs = signal({});
  now = signal(0);
  known = signal(false);
  rows = computed(() => headRows(this.jobs.value, this.now.value));

  // `ended` holds the jobs whose end was heard, so a snap read before the end never brings one back;
  // `lines` the output lines not drawn yet
  #ended = {};
  #lines = {};
  #due = false;

  constructor({ agent, clock, later = null, page = {} }) {
    super();
    this.agent = agent;
    this.clock = clock;
    this.later = later;
    this.now.value = clock.now() / 1000;
    this.own(agent.on((ev) => this.heard(ev)));
    // the page's socket came back: the job table is read again
    if (typeof page.onReconnect === "function") this.own(page.onReconnect(() => void this.readAll()));
    void this.readAll();
    // THE CLOCK: each job's run time, drawn again from what the head holds; it reads nothing
    const ticker = clock.setInterval(() => this.tick(), 1000);
    this.own(() => clock.clearInterval(ticker));
  }

  /** The clock moved: the run times again, when there is a job to show. */
  tick() {
    if (Object.keys(this.jobs.peek()).length) this.now.value = this.clock.now() / 1000;
  }

  /** What a job event of the agent asks of the head. */
  heard(ev) {
    const what = jobHeard(ev);
    if (what === "read") void this.readOne(ev.job_id);
    else if (what === "line" && this.jobs.peek()[ev.job_id]) {
      this.#lines[ev.job_id] = oneLine(ev.line);
      this.#soon();
    } else if (what === "end") {
      this.#ended[ev.job_id] = true;
      delete this.#lines[ev.job_id];
      this.#drop(ev.job_id);
    }
  }

  /** One job's snap (`status {job_id}`): kept while it is a live pipe job, dropped otherwise. */
  readOne(id) {
    return this.agent.call({ type: "status", job_id: id }).then(
      (r) => {
        if (this.disposed || this.#ended[id]) return;
        const j = jobOf(r && Array.isArray(r.jobs) ? r.jobs[0] : null);
        delete this.#lines[id];
        if (j) this.#set(id, j);
        else this.#drop(id);
      },
      () => {},
    );
  }

  /** The agent's job table now (`status`): each live pipe job's snap. */
  readAll() {
    return this.agent.call({ type: "status" }).then(
      (r) => {
        if (this.disposed) return;
        const ids = liveIds(r);
        const kept = {};
        for (const k of Object.keys(this.jobs.peek())) if (ids.includes(Number(k))) kept[k] = this.jobs.peek()[k];
        this.jobs.value = kept;
        this.known.value = Array.isArray(r?.jobs);
        return Promise.all(ids.map((id) => this.readOne(id)));
      },
      () => {},
    );
  }

  #set(id, job) {
    this.jobs.value = { ...this.jobs.peek(), [id]: job };
  }

  #drop(id) {
    const { [id]: _gone, ...rest } = this.jobs.peek();
    this.jobs.value = rest;
  }

  // output lines come fast: one draw per frame
  #soon() {
    if (!this.later) return this.#flush();
    if (this.#due) return;
    this.#due = true;
    this.later(() => this.#flush());
  }

  #flush() {
    this.#due = false;
    if (this.disposed) return;
    const jobs = { ...this.jobs.peek() };
    for (const [id, line] of Object.entries(this.#lines)) if (jobs[id]) jobs[id] = { ...jobs[id], last: line };
    this.#lines = {};
    this.jobs.value = jobs;
  }
}

/** The view: `box` (the head) drawn from `vm.rows`; with no job, the count alone; hidden until the job table was read. */
export function render(box, vm) {
  const rows = vm.rows.value;
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    e.className = cls;
    e.textContent = text;
    return e;
  };
  box.textContent = "";
  box.hidden = !vm.known.value;
  box.appendChild(el("div", "n", countText(rows.length)));
  for (const r of rows) {
    const line = el("div", "j", "");
    line.appendChild(el("span", "id", r.id));
    const cmd = el("span", "cmd", r.cmd);
    cmd.title = r.cmd;
    line.appendChild(cmd);
    if (r.run) line.appendChild(el("span", "run", r.run));
    line.appendChild(el("span", "st " + r.state, r.state));
    const last = el("span", "last", r.last);
    last.title = r.last;
    line.appendChild(last);
    box.appendChild(line);
  }
}

function mountHead(ctx) {
  const style = document.createElement("style");
  style.textContent = HEAD_CSS;
  ctx.root.appendChild(style);
  const box = document.createElement("div");
  box.className = "jobs-head";
  box.hidden = true;
  ctx.body.appendChild(box);
  const clock = {
    now: () => Date.now(),
    setInterval: (fn, ms) => globalThis.setInterval(fn, ms),
    clearInterval: (id) => globalThis.clearInterval(id),
  };
  const later = typeof requestAnimationFrame === "function" ? (fn) => requestAnimationFrame(fn) : null;
  const vm = new ExecTermVM({ agent: ctx.agent, clock, later, page: ctx.page });
  const off = view(box, vm, (b, m) => {
    ctx.body.style.setProperty("--term-top", headRoom(m.rows.value.length));
    render(b, m);
  });
  return () => {
    off();
    vm.dispose();
    box.remove();
    ctx.body.style.removeProperty("--term-top");
    style.remove();
  };
}

export function mount(ctx) {
  const offTerm = ctx.page.terminal(ctx);
  const offHead = mountHead(ctx);
  return () => {
    offHead();
    if (typeof offTerm === "function") offTerm();
  };
}
