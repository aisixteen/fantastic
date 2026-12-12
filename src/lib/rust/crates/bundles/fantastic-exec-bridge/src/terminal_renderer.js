// exec_bridge's renderer: the page's own terminal (xterm in ctx.root, the shared WebGL
// atlas), driving this agent through its `web_call` (start, write, ack, resize, status,
// output, paste_image, interrupt). The page's terminal service is the whole drawing, but
// for THE AGENT'S HEAD (#1002): a strip over the terminal's top with the agent's live pipe
// jobs, one line each (the job's id, its command, how long it has run, its state, its last
// output line). The head reads the agent's own `status` (its web_call) and is kept live by
// the agent's own job events (`ctx.agent.on`: `job_started`, `progress`, `job_done`); an
// ended job leaves. A PTY job is the terminal itself, not a line of the head. No job: no head.

var HEAD_CSS = `
.jobs-head{position:absolute;top:0;left:0;right:0;z-index:5;max-height:45%;overflow-y:auto;box-sizing:border-box;padding:4px 10px 5px;background:var(--fc-color-surface-raised);border-bottom:1px solid var(--fc-color-line-button);font:11px/1.55 var(--fc-font-family-mono);color:var(--fc-color-text-primary)}
.jobs-head[hidden]{display:none}
.jobs-head .n{font-weight:600;color:var(--fc-color-text-muted)}
.jobs-head .j{display:flex;align-items:baseline;gap:8px;min-width:0;white-space:nowrap}
.jobs-head .id,.jobs-head .run{flex:none;color:var(--fc-color-text-muted)}
.jobs-head .cmd{flex:0 1 auto;min-width:0;overflow:hidden;text-overflow:ellipsis}
.jobs-head .st{flex:none;color:var(--fc-color-status-ok)}
.jobs-head .st.stopping{color:var(--fc-color-status-warn)}
.jobs-head .last{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis;color:var(--fc-color-text-subtle)}
`;

// pure
// a live pipe job of the agent: running or stopping (an ended job leaves), not a PTY job
var LIVE = { running: true, stopping: true };
function isLive(j) {
  return !!j && typeof j === "object" && j.pty !== true && Object.prototype.hasOwnProperty.call(LIVE, j.status);
}
// the ids of the live pipe jobs in a short `status` reply (`{jobs: [{job_id, status, pty, ...}]}`)
function liveIds(reply) {
  var jobs = reply && Array.isArray(reply.jobs) ? reply.jobs : [];
  return jobs.filter(function (j) { return isLive(j) && typeof j.job_id === "number"; }).map(function (j) { return j.job_id; });
}
function oneLine(t) { return String(t == null ? "" : t).replace(/\s+/g, " ").trim(); }
// the command line a job runs: its command and its args, space-joined
function cmdText(command, args) {
  return [command].concat(Array.isArray(args) ? args : []).filter(function (x) { return typeof x === "string" && x !== ""; }).join(" ");
}
// one job as the head keeps it, from a full `status {job_id}` snap; null when it is no live pipe job
function jobOf(snap) {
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
function runText(secs) {
  var s = Math.max(0, Math.floor(secs));
  if (s < 60) return s + "s";
  if (s < 3600) return Math.floor(s / 60) + "m";
  if (s < 86400) {
    var m = Math.floor((s % 3600) / 60);
    return Math.floor(s / 3600) + "h" + (m ? " " + m + "m" : "");
  }
  return Math.floor(s / 86400) + "d";
}
// "1 job", "2 jobs"
function countText(n) { return n + (n === 1 ? " job" : " jobs"); }
// the head's lines at `now` (epoch seconds), oldest job first: {id: "#7", cmd, run, state, last}
function headRows(jobs, now) {
  return Object.keys(jobs).map(function (k) { return jobs[k]; }).sort(function (a, b) { return a.id - b.id; }).map(function (j) {
    return { id: "#" + j.id, cmd: j.cmd, run: j.started === null ? "" : runText(now - j.started), state: j.status, last: j.last };
  });
}
// what a job event asks of the head: "read" (a job started: read its snap), "line" (a job wrote an
// output line), "end" (a job ended), or "" (nothing: a copy of a call made to the agent, a refusal)
function jobHeard(ev) {
  if (!ev || typeof ev !== "object" || typeof ev.error === "string" || typeof ev.job_id !== "number") return "";
  if (ev.type === "job_started") return "read";
  if (ev.type === "progress") return typeof ev.line === "string" ? "line" : "";
  if (ev.type === "job_done") return "end";
  return "";
}
// end pure

function mountHead(ctx) {
  var style = document.createElement("style");
  style.textContent = HEAD_CSS;
  ctx.root.appendChild(style);
  var box = document.createElement("div");
  box.className = "jobs-head";
  box.hidden = true;
  ctx.body.appendChild(box);
  // {id: job}; `ended` holds the jobs whose end was heard, so a snap read before the end never brings one back
  var jobs = {}, ended = {}, gone = false, due = false;
  var later = typeof requestAnimationFrame === "function" ? requestAnimationFrame : null;
  function el(tag, cls, text) {
    var e = document.createElement(tag);
    e.className = cls;
    e.textContent = text;
    return e;
  }
  function paint() {
    due = false;
    if (gone) return;
    var rows = headRows(jobs, Date.now() / 1000);
    box.textContent = "";
    box.hidden = rows.length === 0;
    if (!rows.length) return;
    box.appendChild(el("div", "n", countText(rows.length)));
    rows.forEach(function (r) {
      var line = el("div", "j", "");
      line.appendChild(el("span", "id", r.id));
      var cmd = el("span", "cmd", r.cmd);
      cmd.title = r.cmd;
      line.appendChild(cmd);
      if (r.run) line.appendChild(el("span", "run", r.run));
      line.appendChild(el("span", "st " + r.state, r.state));
      var last = el("span", "last", r.last);
      last.title = r.last;
      line.appendChild(last);
      box.appendChild(line);
    });
  }
  // output lines come fast: one paint per frame
  function paintSoon() {
    if (!later) return paint();
    if (due) return;
    due = true;
    later(paint);
  }
  // one job's snap (`status {job_id}`): kept while it is a live pipe job, dropped otherwise
  function readOne(id) {
    return ctx.agent.call({ type: "status", job_id: id }).then(function (r) {
      if (gone || ended[id]) return;
      var j = jobOf(r && Array.isArray(r.jobs) ? r.jobs[0] : null);
      if (j) jobs[id] = j;
      else delete jobs[id];
      paint();
    }, function () {});
  }
  // the agent's job table now (`status`): each live pipe job's snap
  function readAll() {
    return ctx.agent.call({ type: "status" }).then(function (r) {
      if (gone) return;
      var ids = liveIds(r);
      Object.keys(jobs).forEach(function (k) { if (ids.indexOf(Number(k)) < 0) delete jobs[k]; });
      paint();
      return Promise.all(ids.map(readOne));
    }, function () {});
  }
  var off = ctx.agent.on(function (ev) {
    var what = jobHeard(ev);
    if (what === "read") readOne(ev.job_id);
    else if (what === "line" && jobs[ev.job_id]) {
      jobs[ev.job_id].last = oneLine(ev.line);
      paintSoon();
    } else if (what === "end") {
      ended[ev.job_id] = true;
      delete jobs[ev.job_id];
      paint();
    }
  });
  readAll();
  // THE CLOCK: each job's run time, drawn again from what the head holds; it reads nothing
  var ticker = setInterval(function () { if (Object.keys(jobs).length) paint(); }, 1000);
  return function () {
    gone = true;
    if (typeof off === "function") off();
    clearInterval(ticker);
    box.remove();
    style.remove();
  };
}

export function mount(ctx) {
  var offTerm = ctx.page.terminal(ctx);
  var offHead = mountHead(ctx);
  return function () {
    offHead();
    if (typeof offTerm === "function") offTerm();
  };
}
