// THE CHAT VIEW'S STATE (#1251, #923): one plain model per agent per page, and the pure steps on it.
// The page keeps the model (`ctx.page.keep`) when the view goes (an agent switch, a remount), so what
// the person had in flight is still there when the view mounts again; the view only renders it.
// No DOM, no calls, no clock in here: inputs (an ack, rows read, an event, a scroll) in, state out.
// This text is put in front of the renderer's own (`chat_bundle.rs`): its names are the renderer's too, and
// the renderer's `mount` hands them to the view-model (`ChatVM`'s `state`); a unit imports this file.

// state
var END_PX = 2; // the view shows the end within this many px of it (the browser rounds a scroll to a fraction of a px)
var RUNNING = { thinking: 1, streaming: 1, tool_calling: 1 };
var OVER = { done: 1, failed: 1, stalled: 1, paused: 1, idle: 1 };

// a fresh model; `me` is this page's client id for the agent (its pass events carry it back)
export function cmNew(me) {
  return {
    me: me,
    n: 0,
    // my queued sends, oldest first: {n, text, re, since} (`re`: the stored row id from the send ack, once it came; `since`: the last row read when it was sent)
    queued: [],
    // the phase of the agent's call, how its last call ended, the questions it asked, its own line
    phase: "idle", reason: "", asks: 0, askTs: 0, line: null,
    // a call of the agent runs (whoever made it); the send id of this page's own running call
    running: false, inflight: null,
    // the call in flight ({target, verb}) and the exec jobs started and not ended yet (id -> true)
    call: null, jobs: {},
    // the cursors: the first and the last stored row drawn
    firstRow: 0, lastRow: 0,
    // rows may have been missed (a reconnect, dropped events): the next read draws the stored rows again
    stale: false,
    // the chat's running cost in USD (#970), from the newest row that carries it (`costRow`); null while no pass was priced
    cost: null, costRow: 0,
    following: true, scroll: 0,
    draft: ""
  };
}

// MY QUEUED SENDS
export function cmQueue(m, text) {
  var q = { n: ++m.n, text: text, re: null, since: m.lastRow };
  m.queued.push(q);
  return q;
}
export function cmUnqueue(m, q) {
  var i = m.queued.indexOf(q);
  if (i >= 0) m.queued.splice(i, 1);
  return i >= 0;
}
// the send's ack named the stored row: `re`. A row already read (its read came first) settles it now.
// True when the send settled.
export function cmAcked(m, q, re) {
  if (typeof re !== "number") return false;
  q.re = re;
  if (re <= m.lastRow) return cmUnqueue(m, q);
  return false;
}
// rows read from the store (their ids, roles and person texts, in order): the cursors move, and every
// queued send whose stored row is among them settles, a send not acked yet by its text. Returns the
// sends that settled. `textOf(row)`: the person's text of a user row, or null.
export function cmSeen(m, rows, textOf) {
  var settled = [];
  rows.forEach(function (r) {
    if (typeof r.id !== "number") return;
    m.lastRow = Math.max(m.lastRow, r.id);
    if (m.firstRow === 0 || r.id < m.firstRow) m.firstRow = r.id;
    var at = -1;
    for (var i = 0; i < m.queued.length; i++) {
      var q = m.queued[i];
      if (q.re === r.id || (q.re === null && r.id > q.since && r.role === "user" && textOf(r) === q.text)) { at = i; break; }
    }
    if (at >= 0) settled.push(m.queued.splice(at, 1)[0]);
    // the running cost the row carries (`attributes.cost.running`), the newest row's
    var run = r.attributes && r.attributes.cost && r.attributes.cost.running;
    if (run && typeof run.usd === "number" && r.id >= m.costRow) { m.costRow = r.id; m.cost = run.usd; }
    // an exec job's end message: the job is not waited on any more
    var j = /^\[exec job (\d+) ended\]/.exec(typeof r.head === "string" ? r.head : "");
    if (j && r.role === "user") delete m.jobs[j[1]];
  });
  return settled;
}
// the transcript was drawn from the stored rows `first`..`last`
export function cmDrawn(m, first, last) {
  if (typeof last === "number" && last > 0) m.lastRow = last;
  if (typeof first === "number") m.firstRow = first;
}

// COST (#970): USD as the person reads it, from the row event's `attributes.cost`; an unpriced
// pass (or a row with no cost) shows nothing, never $0
export function usdText(usd) {
  if (typeof usd !== "number" || !isFinite(usd) || usd < 0) return "";
  return "$" + usd.toFixed(usd >= 1 ? 2 : usd >= 0.01 ? 3 : 4);
}
// the small cost on an assistant row: its pass's `usd`; "" when unpriced
export function passCost(row) {
  var c = row && row.attributes && row.attributes.cost;
  return c && c.unpriced !== true && typeof c.usd === "number" ? usdText(c.usd) : "";
}
// the chat's total in the head; "" while no pass was priced
export function runningCost(m) { return m.cost === null ? "" : usdText(m.cost); }

// THE AGENT'S STATE
export function cmPhase(m, phase, reason) {
  m.phase = phase;
  if (reason !== undefined) m.reason = reason;
  if (OVER[phase] === 1) m.call = null;
}
// the agent's call starts or ends a tool call: {target, verb, reply}
export function cmTool(m, t) {
  var done = typeof t.reply === "string";
  m.call = done ? null : { target: t.target || "", verb: t.verb || "" };
  if (done) {
    // an exec job that started and is still running: waited on until its end message is stored
    var j = null;
    try { j = JSON.parse(t.reply); } catch (e) { /* not JSON: no job */ }
    if (j && typeof j === "object" && typeof j.job_id === "number" && !("exit_code" in j) && j.status !== "done" && j.status !== "failed") m.jobs[String(j.job_id)] = true;
  }
}
// rows may be missing: the next read draws the stored rows again
export function cmStale(m) { m.stale = true; }
// a reconnect or dropped events: whatever the view held of a running call is not known any more
export function cmLost(m) {
  m.stale = true;
  m.inflight = null;
  m.running = false;
  m.call = null;
}

// THE LIVE STATUS ROW (#1250): never stored, drawn at the bottom of the conversation from the model
export function cmStatus(m) {
  if (m.asks > 0) return "asks you";
  if (RUNNING[m.phase] === 1) {
    if (m.phase === "tool_calling" && m.call) return "calling " + (m.call.target ? m.call.target + " " : "") + m.call.verb + "…";
    return m.phase === "thinking" ? "thinking…" : m.phase === "streaming" ? "writing…" : "using tools…";
  }
  var ids = Object.keys(m.jobs);
  if (ids.length > 0) return "waiting on job " + ids[0] + (ids.length > 1 ? " (+" + (ids.length - 1) + ")" : "");
  return "";
}

// FOLLOWING (#1242, #1289): at the last message the view follows new rows; scrolled up it does not.
// Any scroll up stops following, however small; reaching the end again (or the down control) resumes
// it; a scroll that only moved down, short of the end, leaves it as it was. A shrink of the content
// that pulls the view up keeps it at the end, so it never reads as the reader's scroll.
export function cmScrolled(m, top, height, client) {
  var up = top < m.scroll;
  m.scroll = top;
  if (height - top - client < END_PX) m.following = true;
  else if (up) m.following = false;
}
export function cmFollow(m) { m.following = true; }
// the "down" control is offered while the reader is not at the last message
export function cmDownShown(m) { return !m.following; }
// the composer: Enter or the button sends the text; with none, the button stops a running call
export function cmSendAction(typed, inflight) { return typed.trim() !== "" ? "send" : inflight ? "stop" : "send"; }

// THE CHAT'S JOBS AND MONITORS (#1290), read from the holders: the exec agents the chat may start
// jobs on (its own lines, `can`: a call line naming `start`, `run`, `monitor` or `*`), each one's
// `status` and `monitors`, whose rows name the `starter`. A PTY job is a terminal, not counted.
var HOLD_VERBS = { start: 1, run: 1, monitor: 1, "*": 1 };
var LIVE_JOB = { running: 1, stopping: 1 };
// the agents of `can` that may hold this chat's jobs, in the order the lines name them
export function holdTargets(can) {
  if (!can || typeof can !== "object" || Array.isArray(can)) return [];
  return Object.keys(can).filter(function (id) {
    if (/^[$@#]/.test(id)) return false;
    var call = can[id] && typeof can[id] === "object" ? can[id].call : null;
    var verbs = Array.isArray(call) ? call : typeof call === "string" ? [call] : [];
    return verbs.some(function (v) { return HOLD_VERBS[v] === 1; });
  });
}
// a holder's `status` reply: the live pipe jobs `me` started, or null when it is no job table (a refusal, another bundle)
export function heldJobs(me, reply) {
  if (!reply || typeof reply !== "object" || typeof reply.error === "string" || !Array.isArray(reply.jobs)) return null;
  return reply.jobs.filter(function (j) { return j && j.starter === me && j.pty !== true && LIVE_JOB[j.status] === 1 && typeof j.job_id === "number"; });
}
// a holder's `monitors` reply: the running monitors `me` filed ([] when none or no list)
export function heldMonitors(me, reply) {
  var all = reply && Array.isArray(reply.monitors) ? reply.monitors : [];
  return all.filter(function (x) { return x && x.starter === me && x.status === "running" && typeof x.monitor_id === "number"; });
}
// the head's count: "1 job", "2 jobs · 1 monitor"; "" for none
export function heldText(jobs, monitors) {
  var out = [];
  if (jobs > 0) out.push(jobs + (jobs === 1 ? " job" : " jobs"));
  if (monitors > 0) out.push(monitors + (monitors === 1 ? " monitor" : " monitors"));
  return out.join(" \u00b7 ");
}
// how long a job has run, `secs` seconds: "42s", "3m", "1h 5m", "2d"
export function runText(secs) {
  var s = Math.max(0, Math.floor(secs));
  if (s < 60) return s + "s";
  if (s < 3600) return Math.floor(s / 60) + "m";
  if (s < 86400) { var m = Math.floor((s % 3600) / 60); return Math.floor(s / 3600) + "h" + (m ? " " + m + "m" : ""); }
  return Math.floor(s / 86400) + "d";
}
function oneLine(t) { return String(t == null ? "" : t).replace(/\s+/g, " ").trim(); }
// one line of the opened list for a job, from its row (a full `status {job_id}` snap where read)
// at `now` (epoch seconds): "job 7 on shell · cargo build · 3m · running · Compiling foo"
export function jobLine(holder, j, now) {
  var cmd = [j.command].concat(Array.isArray(j.args) ? j.args : []).filter(function (x) { return typeof x === "string" && x !== ""; }).join(" ");
  var parts = ["job " + j.job_id + " on " + holder];
  if (cmd) parts.push(cmd);
  if (typeof j.started_at === "number") parts.push(runText(now - j.started_at));
  parts.push(String(j.status || ""));
  var last = oneLine(j.last_line);
  if (last) parts.push(last);
  return parts.join(" \u00b7 ");
}
// one line of the opened list for a monitor: what it watches, "monitor 3 on shell · job 7 · match 'ERROR' · build"
export function monitorLine(holder, x) {
  var parts = ["monitor " + x.monitor_id + " on " + holder, "job " + x.job_id];
  parts.push(typeof x.match === "string" && x.match !== "" ? "match '" + x.match + "'" : "every line");
  if (typeof x.label === "string" && x.label !== "") parts.push(x.label);
  return parts.join(" \u00b7 ");
}
// a holder's event that changes what it holds: a job started or ended, a monitor filed, ended or
// dead (a copy of a `monitor` / `unmonitor` call is one); a refusal or an output line is not
var HOLD_EVENTS = { job_started: 1, job_done: 1, monitor: 1, unmonitor: 1, monitor_dead: 1 };
export function holdHeard(ev) {
  return !!ev && typeof ev === "object" && typeof ev.error !== "string" && HOLD_EVENTS[ev.type] === 1;
}
// end state
