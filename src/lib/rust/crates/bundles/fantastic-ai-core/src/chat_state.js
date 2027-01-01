// THE CHAT VIEW'S STATE (#1251, #923): one plain model per agent per page, and the pure steps on it.
// The page keeps the model (`ctx.page.keep`) when the view goes (an agent switch, a remount), so what
// the person had in flight is still there when the view mounts again; the view only renders it.
// No DOM, no calls, no clock in here: inputs (an ack, rows read, an event, a scroll) in, state out.
// This text is put in front of the renderer's own (`chat_bundle.rs`): its names are the renderer's too, and
// the renderer's `mount` hands them to the view-model (`ChatVM`'s `state`); a unit imports this file.

// state
var END_PX = 2; // the view shows the end within this many px of it (the browser rounds a scroll to a fraction of a px)
var RUNNING = { thinking: 1, streaming: 1, retrying: 1 };

// a fresh model; `me` is this page's client id for the agent (its pass events carry it back)
export function cmNew(me) {
  return {
    me: me,
    n: 0,
    // my queued sends, oldest first: {n, text, re, since} (`re`: the stored row id from the send ack, once it came; `since`: the last row read when it was sent;
    // `cut`: why it is not known to have come, when the socket closed before its ack)
    queued: [],
    // the phase of the agent's call, how its last call ended, the questions it asked, its own line
    phase: "idle", reason: "", asks: 0, askTs: 0, line: null,
    // what the running call's last retry says: "malformed, retry 1 of 2"
    retry: "",
    // the pass that ended said that replies to its calls are out
    told: false,
    // a call of the agent runs (whoever made it); the send id of this page's own running call
    running: false, inflight: null,
    // when the running call began (the kernel's clock, in seconds; 0: none runs), and the call a waiting message's "Send now" cut
    since: 0, cut: 0,
    // the calls whose reply is still out ({target, verb}, in order), from the rows drawn; what the chat's own calls run (#1290): the exec jobs
    // started and not ended yet (job id -> the agent the call went to), the monitors filed
    // (monitor id -> {target, job, row}: its agent, its job, the reply that filed it) and the ids
    // known ended, never counted again
    calls: [], jobs: {}, monitors: {}, ended: {},
    // the cursors: the smallest and the largest id drawn
    firstRow: 0, lastRow: 0,
    // the chat's whole rows read so far ({from, last, rows}: every one after row `from` up to row `last`); null: none
    whole: null,
    // what each stored row says, as it was read from its text, by its id (the renderer's `readRow`)
    said: new Map(),
    // rows may have been missed (a reconnect, dropped events): the next read draws the stored rows again
    stale: false,
    // the chat's running cost in USD (#970), from the newest row that carries it (`costRow`); null while no pass was priced
    cost: null, costRow: 0,
    // what the chat runs on, as its reflect says it ({backend, model, window}), and its newest answer's counts:
    // the request it was built from (`sent`) and the chat's sum (`used`); null while none is known
    about: { backend: "", model: "", window: 0, setup: false, robot: "" }, sent: null, used: null, usedRow: 0,
    following: true, scroll: 0, client: 0,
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
// a stored row's text, or its head (a digest flattens its newlines), is the sent one's
function sameText(row, sent) { return row !== null && row.replace(/\n/g, " ") === sent.replace(/\n/g, " "); }
// a send that never came: it leaves the queue, and its text is the draft again, before what was typed since
export function cmReturned(m, q) {
  if (cmUnqueue(m, q)) m.draft = m.draft === "" ? q.text : q.text + "\n" + m.draft;
}
// rows read from the store (their ids, roles and person texts, in order): the cursors move, and every
// queued send whose stored row is among them settles, a send not acked yet by its text. Returns the
// sends that settled, each with its row's id as `re`. `textOf(row)`: the person's text of a user row,
// or null; `own`: the chat's id.
export function cmSeen(m, rows, textOf, own) {
  var settled = [];
  rows.forEach(function (r) {
    if (typeof r.id !== "number") return;
    m.lastRow = Math.max(m.lastRow, r.id);
    if (m.firstRow === 0 || r.id < m.firstRow) m.firstRow = r.id;
    var at = -1;
    for (var i = 0; i < m.queued.length; i++) {
      var q = m.queued[i];
      if (q.re === r.id || (q.re === null && r.id > q.since && r.role === "user" && sameText(textOf(r), q.text))) { at = i; break; }
    }
    if (at >= 0) {
      m.queued[at].re = r.id;
      settled.push(m.queued.splice(at, 1)[0]);
    }
    // the running cost the row carries (`attributes.cost.running`), the newest row's the chat wrote:
    // a fork's copied rows carry its parent's
    var run = r.attributes && (!r.attributes.source || r.attributes.source === own) && r.attributes.cost && r.attributes.cost.running;
    if (run && typeof run.usd === "number" && r.id >= m.costRow) { m.costRow = r.id; m.cost = run.usd; }
    // the token counts, the same way: the newest answer the chat wrote that carries them
    var a = r.role === "assistant" && r.attributes && (!r.attributes.source || r.attributes.source === own) ? r.attributes : null;
    var sum = a && a.used && a.used.running && a.used.running.total;
    if (sum && r.id >= m.usedRow) { m.usedRow = r.id; m.used = sum; m.sent = a.window || null; }
  });
  return settled;
}
// the transcript was drawn from the stored rows `first`..`last`
export function cmDrawn(m, first, last) {
  if (typeof last === "number" && last > 0) m.lastRow = last;
  if (typeof first === "number") m.firstRow = first;
}

// THE ROWS A VIEW HOLDS (#1520): a stored row never changes, so the newest rows are the ones read before and those
// stored since. `sentOrder`: history rows as the conversation stands, the kernel's own order (fantastic-ai memory.rs
// `sent_order`): what came from outside while an answer was written was in no request of it, and stands after it.
var OUTSIDE = { notice: 1, reply: 1, message: 1, late: 1 };
export function sentOrder(rows) {
  // the row an answer's request ended with
  var asked = function (r) { return (r.role === "assistant" || r.kind === "attempt") && typeof r.parent === "number" && r.parent < r.id ? r.parent : null; };
  // per such row, the newest row of its answer
  var ends = new Map();
  rows.forEach(function (r) { var p = asked(r); if (p !== null) ends.set(p, Math.max(r.id, ends.get(p) || 0)); });
  var keyed = rows.map(function (r) {
    var p = asked(r);
    // a digest's `kind` is the row's role where it has none
    if (p === null && r.kind && r.kind !== r.role && OUTSIDE[r.kind] !== 1) ends.forEach(function (end, from) { if (from < r.id && r.id < end && (p === null || from > p)) p = from; });
    return { at: p === null ? r.id : p, after: p === null ? 0 : 1, row: r };
  });
  return keyed.sort(function (a, b) { return a.at - b.at || a.after - b.after || a.row.id - b.row.id; }).map(function (k) { return k.row; });
}
// the newest `keep` rows from the ones held ({rows, total}: how many the chat has) and the answer to `history {after}`
// the last of them: {rows, total}. null: what is held may be wrong, and the rows are read again: a fold or a clear
// came, the count is another one (another store, a row that was missed), or a row stands where no row is held
export function cmJoined(held, reply, keep) {
  var fresh = reply && Array.isArray(reply.rows) ? reply.rows : null;
  if (held === null || fresh === null || typeof reply.next === "number" || reply.total !== held.total + fresh.length) return null;
  if (fresh.length === 0) return held;
  if (fresh.some(function (r) { return typeof r.id !== "number" || r.kind === "fold" || r.kind === "clear"; })) return null;
  var rows = sentOrder(held.rows.concat(fresh));
  if (held.rows.length < held.total && rows[0] !== held.rows[0]) return null;
  return { rows: rows.slice(-keep), total: reply.total };
}

// COST (#970): USD as the person reads it, from the row event's `attributes.cost`; an unpriced
// pass (or a row with no cost) shows nothing, never $0
export function usdText(usd) {
  if (typeof usd !== "number" || !isFinite(usd) || usd < 0) return "";
  return "$" + usd.toFixed(usd >= 1 ? 2 : usd >= 0.01 ? 3 : 4);
}
// the small cost on an assistant row, or on a run of them: the `usd` of its passes, summed; ""
// when none was priced
export function passCost(...rows) {
  var usd = null;
  rows.forEach(function (row) {
    var c = row && row.attributes && row.attributes.cost;
    if (c && c.unpriced !== true && typeof c.usd === "number") usd = (usd || 0) + c.usd;
  });
  return usdText(usd);
}
// the chat's total in the head; "" while no pass was priced
export function runningCost(m) { return m.cost === null ? "" : usdText(m.cost); }

// WHAT THE CHAT RUNS ON AND USED: the parts of its line, each {part, text, title}; what is not known is left out
var n0 = function (v) { return typeof v === "number" && isFinite(v) && v > 0 ? v : 0; };
export function countText(n) {
  if (n < 1000) return String(n);
  // 999.5 of a unit is read as 1 of the next one
  var at = 0, v = n / 1e3;
  while (v >= 999.5 && at < 3) { v /= 1e3; at++; }
  return v.toFixed(v < 9.95 ? 1 : 0).replace(/\.0$/, "") + ["k", "M", "B", "T"][at];
}
// a count in full, its thousands apart
function whole(n) { return String(n).replace(/\B(?=(\d{3})+$)/g, "\u202f"); }
function promptOf(c) { return n0(c.prompt) + n0(c.cache_read) + n0(c.cache_write); }
export function aboutParts(m) {
  var out = [], a = m.about, u = m.used;
  if (a.backend) out.push({ part: "backend", text: a.backend.replace(/_backend$/, ""), title: "the AI backend: " + a.backend });
  if (a.model) out.push({ part: "model", text: a.model, title: "the model: " + a.model });
  var sent = m.sent ? promptOf(m.sent) : 0;
  if (sent > 0) out.push({ part: "context", text: "context " + countText(sent) + (a.window ? " of " + countText(a.window) : ""), title: "tokens of the last request" + (a.window ? ", of the " + whole(a.window) + " the chat may fill: " : ": ") + whole(sent) });
  if (u) {
    var asked = promptOf(u), made = n0(u.completion);
    if (asked + made > 0) out.push({ part: "tokens", text: countText(asked + made) + " tokens", title: "tokens used since the chat began: " + whole(asked) + " in, " + whole(made) + " out" });
    // a backend that does not say what its cache served shows no hit, never 0 %
    if (typeof u.cache_read === "number" && asked > 0) out.push({ part: "cache", text: "cache " + Math.round((100 * u.cache_read) / asked) + "%", title: "input tokens served from the backend's cache: " + whole(u.cache_read) + " of " + whole(asked) });
  }
  return out;
}

// THE AGENT'S STATE
export function cmPhase(m, phase, reason) {
  m.phase = phase;
  if (reason !== undefined) m.reason = reason;
}
// a pass ended and said whether replies to its calls are out (`waits`): known at once, before the rows that hold
// those calls are read (#1502)
export function cmTold(m, detail) { m.told = detail.waits === true; }
// a `retrying` status's detail: the attempt of how many, and whether the call written wrong is asked again or the request
export function cmRetry(m, detail) {
  m.retry = (detail.kind === "call" ? "malformed, " : "") + "retry " + detail.attempt + " of " + detail.of;
}
// true while calls of its last answers are out and no pass runs: a pass that ended well is not
// done before its replies came (#1327)
export function cmCalling(m) {
  return m.calls.length > 0 && RUNNING[m.phase] !== 1 && (m.reason === "" || m.reason === "ok");
}
// rows may be missing: the next read draws the stored rows again
export function cmStale(m) { m.stale = true; }
// a reconnect or dropped events: whatever the view held of a running call is not known any more
export function cmLost(m) {
  m.stale = true;
  m.inflight = null;
  m.running = false;
  m.since = 0;
  m.calls = [];
  m.retry = "";
  m.told = false;
}

// MESSAGES THAT WAIT (#1354): a call reads what was stored when it began; a message stored later waits
// for the next one. `at`: when the running call began, as its events and the status read say it
export function cmRuns(m, at) { m.since = typeof at === "number" ? at : 0; }
// true while a call runs that began before the message stored at `ts`
export function cmWaits(m, ts) { return m.since > 0 && typeof ts === "number" && ts > m.since; }
// "Send now" on a waiting message cuts the running call once: a second press must not cut the call that
// reads the message. True when this press may
export function cmCuts(m) {
  if (m.since === 0 || m.cut === m.since) return false;
  m.cut = m.since;
  return true;
}

// THE LIVE STATUS ROW (#1250): never stored, drawn at the bottom of the conversation from the model
export function cmStatus(m) {
  // the line over the composer counts them (#1260)
  if (m.asks > 0) return "";
  // a view opened during a retry has not heard its count
  if (m.phase === "retrying") return m.retry || "retrying…";
  if (RUNNING[m.phase] === 1) return m.phase === "thinking" ? "thinking…" : "writing…";
  if (cmCalling(m)) return "calling " + m.calls[0].target + " " + m.calls[0].verb + "…" + (m.calls.length > 1 ? " (+" + (m.calls.length - 1) + ")" : "");
  var ids = Object.keys(m.jobs);
  if (ids.length > 0) return "waiting on job " + ids[0] + (ids.length > 1 ? " (+" + (ids.length - 1) + ")" : "");
  return "";
}

// FOLLOWING (#1242, #1289): at the last message the view follows new rows; scrolled up it does not.
// Any scroll up stops following, however small; reaching the end again (or the down control) resumes
// it; a scroll that only moved down, short of the end, leaves it as it was. A shrink of the content
// that pulls the view up keeps it at the end, so it never reads as the reader's scroll; nor does one
// where the view got shorter at the same moment (`client`: it was at the end of the view it had).
export function cmScrolled(m, top, height, client) {
  var up = top < m.scroll, had = m.following ? Math.max(client, m.client) : client;
  m.scroll = top;
  m.client = client;
  if (height - top - had < END_PX) m.following = true;
  else if (up) m.following = false;
}
// The reader opened or closed something in the view: nothing moves, and it follows only where that
// leaves the end in view.
export function cmStay(m, top, height, client) {
  m.scroll = top;
  m.client = client;
  m.following = height - top - client < END_PX;
}
export function cmFollow(m) { m.following = true; }

// THE CHAT GLIDES: what moves goes to its place softly, a part of the way left in each frame, so a
// place that moves on meanwhile is only a longer way. `ms` is the time since the frame before.
var GLIDE_MS = 90;
/** What is left of the way `d` (px) after `ms`; the last half pixel is done at once. */
export function cmGlide(d, ms) {
  var left = d * Math.exp(-Math.max(0, ms) / GLIDE_MS);
  return Math.abs(left) < 0.5 ? 0 : left;
}
/** From where the view glides to its end: where it is, but never more than one view away. */
export function cmGlideFrom(top, end, client) { return Math.max(top, end - client); }
/** How far a row is drawn from its place after it moved: it was `was` px below the view's top and is `now`, and was
 *  drawn `off` from there. A row drawn below its place would make the content longer, so it goes at once where its
 *  foot would pass `room` (px to the content's end); so does a move over a whole view. */
export function cmMoved(off, was, now, room, client) {
  var d = off + was - now;
  return Math.abs(d) < 1 || Math.abs(d) > client || d > room ? 0 : d;
}
// the "down" control is offered while the reader is not at the last message
export function cmDownShown(m) { return !m.following; }
// the composer: Enter or the button sends the text; with none, the button stops a running call
export function cmSendAction(typed, inflight) { return typed.trim() !== "" ? "send" : inflight ? "stop" : "send"; }

// THE CHAT'S OWN JOBS AND MONITORS (#1290), from its own calls only: the reply to a `start` or `run`
// it made names the job that runs (`job_id`, while its `status` is running), the reply to a `monitor`
// the monitor it filed (`monitor_id`, on its `job_id`), the reply to an `unmonitor` the monitor that
// ended; the job's end message ends the job and the monitors on it. Each id keeps the agent its call
// went to: that agent's own rows of it are read there (`status {job_id}`, `monitors`). A fact (the
// renderer's `runsOf`) is {reply: {target, verb, text}} or {ended: job id}.
var JOB_VERBS = { start: 1, run: 1 };
var LIVE_JOB = { running: 1, stopping: 1 };
function replyOf(text) {
  try {
    var v = JSON.parse(text);
    return v !== null && typeof v === "object" && !Array.isArray(v) ? v : null;
  } catch (e) { return null; }
}
// id `k` (a job's or a monitor's) ended: it is never counted again, nor is a monitor on a job that ended
function over(m, k) {
  var moved = m.jobs[k] !== undefined || m.monitors[k] !== undefined;
  delete m.jobs[k];
  delete m.monitors[k];
  m.ended[k] = true;
  Object.keys(m.monitors).forEach(function (id) {
    if (String(m.monitors[id].job) !== k) return;
    delete m.monitors[id];
    m.ended[id] = true;
    moved = true;
  });
  return moved;
}
function replied(m, target, verb, text) {
  var v = target && (JOB_VERBS[verb] === 1 || verb === "monitor" || verb === "unmonitor") ? replyOf(text) : null;
  if (v === null) return false;
  if (JOB_VERBS[verb] === 1) {
    var j = String(v.job_id);
    if (typeof v.job_id !== "number" || v.status !== "running" || m.ended[j] || m.jobs[j] === target) return false;
    m.jobs[j] = target;
    return true;
  }
  if (typeof v.monitor_id !== "number") return false;
  var k = String(v.monitor_id), have = m.monitors[k];
  if (verb === "unmonitor") return have !== undefined && have.target === target && over(m, k);
  // a monitor on a job already ended is not counted
  if (verb !== "monitor" || have !== undefined || m.ended[k] || (typeof v.job_id === "number" && m.ended[String(v.job_id)])) return false;
  m.monitors[k] = { target: target, job: typeof v.job_id === "number" ? v.job_id : null, row: v };
  return true;
}
// the facts, in the order they happened: true when what the chat runs changed
export function cmRan(m, facts) {
  var moved = false;
  facts.forEach(function (f) {
    if (f.reply) moved = replied(m, f.reply.target, f.reply.verb, f.reply.text) || moved;
    else if (typeof f.ended === "number") moved = over(m, String(f.ended)) || moved;
  });
  return moved;
}
// a job's own row, read from its agent (`status {job_id}`): one no longer running has ended, as has
// one the agent holds no more (`not_found` naming that job: a restart emptied its table). The row,
// or null when the read holds none of it (a refusal: it ends nothing)
export function cmJobRow(m, id, reply) {
  if (reply && reply.reason === "not_found" && reply.job_id === id) {
    over(m, String(id));
    return null;
  }
  var r = reply && Array.isArray(reply.jobs) ? reply.jobs[0] : null;
  if (!r || typeof r !== "object" || r.job_id !== id) return null;
  if (LIVE_JOB[r.status] !== 1) over(m, String(id));
  return r;
}
// agent `target`'s `monitors` read: a monitor the chat filed there that the list lacks, or that is no
// longer running (dead), has ended. The chat's own rows there, by id ({} when the read is no list: a refusal)
export function cmMonitorRows(m, target, reply) {
  var all = reply && Array.isArray(reply.monitors) ? reply.monitors : null, out = {};
  if (all === null) return out;
  Object.keys(m.monitors).forEach(function (k) {
    if (m.monitors[k].target !== target) return;
    var r = null;
    all.forEach(function (x) { if (x && String(x.monitor_id) === k) r = x; });
    if (r === null || r.status !== "running") over(m, k);
    else out[k] = r;
  });
  return out;
}
// the count the head shows: "1 job", "2 jobs · 1 monitor"; "" for none
export function runsText(m) {
  var jobs = Object.keys(m.jobs).length, mons = Object.keys(m.monitors).length, out = [];
  if (jobs > 0) out.push(jobs + (jobs === 1 ? " job" : " jobs"));
  if (mons > 0) out.push(mons + (mons === 1 ? " monitor" : " monitors"));
  return out.join(" · ");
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
// one line of the opened list for a job on `target`, from its row (its own `status {job_id}` row
// where read) at `now` (epoch seconds): "job 7 on shell · cargo build · 3m · running · Compiling foo"
export function jobLine(target, j, now) {
  var cmd = [j.command].concat(Array.isArray(j.args) ? j.args : []).filter(function (x) { return typeof x === "string" && x !== ""; }).join(" ");
  var parts = ["job " + j.job_id + " on " + target];
  if (cmd) parts.push(cmd);
  if (typeof j.started_at === "number") parts.push(runText(now - j.started_at));
  parts.push(String(j.status || ""));
  var last = oneLine(j.last_line);
  if (last) parts.push(last);
  return parts.join(" · ");
}
// one line for a monitor on `target`: what it watches, "monitor 3 on shell · job 7 · match 'ERROR' · build"
export function monitorLine(target, x) {
  var parts = ["monitor " + x.monitor_id + " on " + target, "job " + x.job_id];
  parts.push(typeof x.match === "string" && x.match !== "" ? "match '" + x.match + "'" : "every line");
  if (typeof x.label === "string" && x.label !== "") parts.push(x.label);
  return parts.join(" · ");
}
// the opened list: a line per job and per monitor the chat runs, from their rows read (`jobs`,
// `monitors`: by id), else from what the call's reply said
export function runsLines(m, jobs, monitors, now) {
  var out = [];
  Object.keys(m.jobs).forEach(function (k) { out.push(jobLine(m.jobs[k], jobs[k] || { job_id: Number(k), status: "running" }, now)); });
  Object.keys(m.monitors).forEach(function (k) { out.push(monitorLine(m.monitors[k].target, monitors[k] || m.monitors[k].row)); });
  return out;
}
// end state

// BACK TO A MESSAGE (#1355): the chat goes back to a message in place. What comes after it is
// folded into ONE fold row by `context_fold {from, summary}` (after a `stop` of a running answer),
// so the request up to that message stays as the provider cached it. Nothing is deleted: the page
// draws one line where the rows stood and shows them on a press. REWIND_TEXT is the fold's text
// (the model reads it), REWIND_ASK what the person confirms.
export var REWIND_TEXT = "The conversation was taken back to this point; the rows after it were set aside.";
export var REWIND_ASK = "Go back to this message? Only the conversation goes back: files that were changed, jobs that ran and messages that were sent stay as they are. The messages after it are set aside and can still be read here.";
export var REWIND_NONE = "✕ nothing comes after this message";
// the folds among the chat's whole rows (the `rows` verb's, as stored): fold id -> {refs: its
// members' ids, aside: a rewind wrote it}. A REWIND IS KNOWN BY WHO MADE THE FOLD AND WHAT IT TOOK,
// never by its words: the view row stored with the fold (the first `view` row after it) says
// `why: "context_fold"`, and that view ends with the fold: everything after a row was folded.
export function foldsOf(full) {
  var out = new Map(), made = [];
  full.forEach(function (r) {
    if (!r) return;
    if (r.kind === "fold" && typeof r.id === "number" && Array.isArray(r.refs)) {
      out.set(r.id, { refs: r.refs.filter(function (x) { return typeof x === "number"; }), aside: false });
      made.push(r.id);
      return;
    }
    if (r.kind !== "view") return;
    var ids = Array.isArray(r.ids) ? r.ids : [], last = ids.length > 0 ? ids[ids.length - 1] : null;
    made.forEach(function (id) { out.get(id).aside = r.why === "context_fold" && last !== null && typeof last === "object" && last.id === id; });
    made = [];
  });
  return out;
}
// every id under fold `id`: its members, and theirs where a member is a fold
function below(folds, id, out) {
  var f = folds.get(id);
  if (f) f.refs.forEach(function (x) { if (!out.has(x)) { out.add(x); below(folds, x, out); } });
  return out;
}
// the folds of `folds` that `pick` takes and no other such fold holds, each with all it holds: [{id, under}]
function tops(folds, pick) {
  var all = [];
  folds.forEach(function (f, id) { if (pick(f)) all.push({ id: id, under: below(folds, id, new Set()) }); });
  return all.filter(function (a) { return !all.some(function (b) { return b !== a && b.under.has(a.id); }); });
}
// the history rows as the transcript draws them: the rows a rewind set aside are out, and one
// `{id, kind: "aside", n}` stands where the first of them stood (`id`: the rewind's fold; `n`: how
// many rows it set aside, an earlier rewind's among them)
export function rewound(rows, folds) {
  var marks = tops(folds, function (f) { return f.aside; });
  if (marks.length === 0) return rows;
  var out = [], placed = new Set();
  rows.forEach(function (r) {
    var top = marks.find(function (t) { return t.id === r.id || t.under.has(r.id); });
    if (!top) { out.push(r); return; }
    if (placed.has(top.id)) return;
    placed.add(top.id);
    var n = 0;
    top.under.forEach(function (id) { if (!folds.has(id)) n++; });
    out.push({ id: top.id, kind: "aside", n: n });
  });
  return out;
}
// what a rewind to row `m` folds, from the history rows and their folds. The model's view, as far
// as they tell: a row no fold holds is itself; the rows a fold holds are that fold, where the first
// of them stands. `{tries}`: the rows to name as `from`, in order: the first row of the view after
// `m`, and, where that is an answer asked again (`attempt`: it leaves the view once a right answer
// follows, and a row out of the view is refused as `from`), the next (none: nothing comes after `m`).
// A row the model sees only inside a fold is no point, unless it is the fold's last:
// `{inside, before, last}` names the fold and the nearest rows that are points (null: none on that
// side). null: `m` is not among the rows.
export function rewindFrom(rows, folds, m) {
  var all = tops(folds, function () { return true; });
  var topOf = function (id) { return all.find(function (t) { return t.under.has(id); }); };
  var seq = [], last = new Map();
  rows.forEach(function (r) {
    if (typeof r.id !== "number" || r.kind === "fold" || r.kind === "embed" || r.kind === "unembed") return;
    var t = topOf(r.id);
    if (!t) { seq.push({ id: r.id, fold: false, again: r.kind === "attempt" }); return; }
    if (!last.has(t.id)) seq.push({ id: t.id, fold: true, again: false });
    last.set(t.id, r.id);
  });
  var t = topOf(m);
  var at = seq.findIndex(function (e) { return t ? e.fold && e.id === t.id : !e.fold && e.id === m; });
  if (at < 0) return null;
  if (t && last.get(t.id) !== m) {
    var prev = at > 0 ? seq[at - 1] : null;
    return { inside: t.id, before: prev === null ? null : prev.fold ? last.get(prev.id) : prev.id, last: at + 1 < seq.length ? last.get(t.id) : null };
  }
  var tries = [];
  for (var i = at + 1; i < seq.length; i++) {
    tries.push(seq[i].id);
    if (!seq[i].again) break;
  }
  return { tries: tries };
}
// why a row inside a fold is no point, with the nearest ones that are, as the person reads it;
// `said(id)`: the first words of that row
export function rewindInside(plan, said) {
  var near = [];
  if (plan.before !== null) near.push("“" + said(plan.before) + "” before it");
  if (plan.last !== null) near.push("“" + said(plan.last) + "”, the last one in it");
  return "✕ this message is inside a summary the model reads in its place (fold " + plan.inside + "), so the conversation cannot go back to it." + (near.length > 0 ? " The nearest messages it can go back to: " + near.join(", or ") + "." : "");
}
// the first words of a history row, on one line
export function rowSaid(row) {
  var t = oneLine(row && row.head);
  return t.length > 60 ? t.slice(0, 60) + "…" : t;
}
// the line that stands for `n` rows a rewind set aside; a press shows or hides them
export function asideText(n, open) { return n + " row" + (n === 1 ? "" : "s") + " set aside · " + (open ? "hide" : "show"); }
