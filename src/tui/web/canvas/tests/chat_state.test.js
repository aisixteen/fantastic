import { test } from "node:test";
import assert from "node:assert/strict";
import * as api from "../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_state.js";

// THE CHAT VIEW'S STATE (#1251): the model and its pure steps, run with no DOM. The cases of
// #1244 (stale after a reconnect), #1245 (a queued send settles by its stored row), #1249 (the
// queue and the draft are in the model), #1250 (the live status row) and #1242 following.

const texts = (r) => (typeof r["head"] === "string" ? (r["head"]) : null);
const row = (id, role, head) => ({ id, role, head });

test("a fresh model is idle, follows, holds no queue and no draft", () => {
  const m = api.cmNew("web_a");
  assert.deepEqual([m.me, m["phase"], m.following, m.queued.length, m["draft"], m.stale], ["web_a", "idle", true, 0, "", false]);
});

test("a queued send settles when its stored row is read, whatever status events came (#1245)", () => {
  const m = api.cmNew("web_a");
  const q2 = api.cmQueue(m, "M2");
  const q3 = api.cmQueue(m, "M3");
  assert.equal(api.cmAcked(m, q2, 11), false);
  assert.equal(api.cmAcked(m, q3, 12), false);
  assert.deepEqual([q2["re"], q3["re"]], [11, 12], "the ack's row id is kept on the entry");
  // one pass read both and emitted one `thinking` (M2's send id): the model needs no event
  assert.equal(api.cmSeen(m, [row(11, "user", "M2")], texts).length, 1);
  assert.equal(m.queued.length, 1, "M3 still waits for its row");
  assert.equal(api.cmSeen(m, [row(12, "user", "M3"), row(13, "assistant", "both")], texts).length, 1);
  assert.equal(m.queued.length, 0, "both settled");
  assert.equal(m.lastRow, 13);
});

test("an ack that comes after its row was read settles at once; one for a later row waits", () => {
  const m = api.cmNew("web_a");
  api.cmDrawn(m, 5, 20);
  const q = api.cmQueue(m, "late ack");
  assert.equal(api.cmAcked(m, q, 20), true, "the row is already read");
  assert.equal(m.queued.length, 0);
  const w = api.cmQueue(m, "waits");
  assert.equal(api.cmAcked(m, w, 21), false);
  assert.equal(m.queued.length, 1);
});

test("a send not acked yet settles by its text from a row newer than the send, never an older equal one", () => {
  const m = api.cmNew("web_a");
  api.cmDrawn(m, 1, 10);
  api.cmQueue(m, "yes");
  assert.equal(api.cmSeen(m, [row(7, "user", "yes")], texts).length, 0, "an older row is not this send");
  assert.equal(api.cmSeen(m, [row(11, "user", "yes")], texts).length, 1);
});

test("a refused send leaves the queue; an ack without a row id keeps it", () => {
  const m = api.cmNew("web_a");
  const q = api.cmQueue(m, "x");
  assert.equal(api.cmAcked(m, q, undefined), false);
  assert.equal(m.queued.length, 1);
  assert.equal(api.cmUnqueue(m, q), true);
  assert.equal(api.cmUnqueue(m, q), false);
});

test("a reconnect or dropped events mark the model stale and forget the call it thought ran (#1244)", () => {
  const m = api.cmNew("web_a");
  m.inflight = { sendId: "a" };
  api.cmPhase(m, "thinking");
  api.cmLost(m);
  assert.deepEqual([m.stale, m.inflight, m["running"]], [true, null, false]);
  const k = api.cmNew("web_a");
  api.cmStale(k);
  assert.equal(k.stale, true);
});

test("the status row: thinking, writing, a call's target and verb, asks you, waiting on a job; empty when idle (#1250)", () => {
  const m = api.cmNew("web_a");
  assert.equal(api.cmStatus(m), "");
  api.cmPhase(m, "thinking");
  assert.equal(api.cmStatus(m), "thinking…");
  api.cmPhase(m, "streaming");
  assert.equal(api.cmStatus(m), "writing…");
  m.calls = [{ target: "files", verb: "read" }, { target: "shell", verb: "run" }];
  assert.equal(api.cmStatus(m), "writing…", "the pass first");
  api.cmPhase(m, "idle", "ok");
  assert.equal(api.cmStatus(m), "calling files read… (+1)");
  m.calls = [];
  assert.equal(api.cmStatus(m), "", "the replies came: no row");
  m["asks"] = 1;
  assert.equal(api.cmStatus(m), "", "open questions: the line over the composer counts them");
  m["asks"] = 0;
  api.cmRan(m, [{ reply: { target: "shell", verb: "run", text: '{"job_id":12,"status":"running"}' } }]);
  assert.equal(api.cmStatus(m), "waiting on job 12");
  api.cmRan(m, [{ ended: 12 }]);
  assert.equal(api.cmStatus(m), "", "its end message is stored: the wait is over");
});

test("a finished job's reply starts no wait", () => {
  const m = api.cmNew("web_a");
  api.cmRan(m, [
    { reply: { target: "shell", verb: "run", text: '{"job_id":3,"status":"done","exit_code":0}' } },
    { reply: { target: "files", verb: "read", text: "plain text" } },
  ]);
  assert.equal(api.cmStatus(m), "");
});

test("following only at the last message: scrolled up it stops and the down control shows; down resumes (#1242)", () => {
  const m = api.cmNew("web_a");
  assert.equal(api.cmDownShown(m), false, "at the end");
  api.cmScrolled(m, 1600, 2000, 400);
  assert.equal(m.following, true, "at the end");
  api.cmScrolled(m, 100, 2000, 400);
  assert.deepEqual([m.following, api.cmDownShown(m), m.scroll], [false, true, 100]);
  api.cmFollow(m);
  assert.deepEqual([m.following, api.cmDownShown(m)], [true, false]);
});

test("a small scroll up while following stops following; only the end resumes it (#1289)", () => {
  const m = api.cmNew("web_a");
  api.cmScrolled(m, 1600, 2000, 400);
  assert.equal(m.following, true, "at the end");
  // a few px up, well inside the old 48 px zone: the reader left the end
  api.cmScrolled(m, 1590, 2000, 400);
  assert.deepEqual([m.following, api.cmDownShown(m), m.scroll], [false, true, 1590]);
  // a scroll down short of the end leaves it scrolled up
  api.cmScrolled(m, 1595, 2000, 400);
  assert.equal(m.following, false, "short of the end");
  // reaching the end resumes (a fraction of a px is the browser's rounding)
  api.cmScrolled(m, 1599.5, 2000, 400);
  assert.deepEqual([m.following, api.cmDownShown(m)], [true, false]);
  // the view's own jump to the end after content grew keeps following
  api.cmScrolled(m, 1700, 2100, 400);
  assert.equal(m.following, true);
});

test("content that shrinks pulls the view to the new end: still following; scrolled up, a shrink resumes nothing (#1289)", () => {
  const m = api.cmNew("web_a");
  api.cmScrolled(m, 1600, 2000, 400);
  // a redraw with fewer rows: the browser clamps the view to the new end
  api.cmScrolled(m, 1200, 1600, 400);
  assert.equal(m.following, true, "clamped to the end, not the reader's scroll");
  // scrolled up, a shrink is still no reason to follow
  api.cmScrolled(m, 300, 1600, 400);
  assert.equal(m.following, false);
  api.cmScrolled(m, 300, 1500, 400);
  assert.equal(m.following, false);
});

test("following: a view that got shorter as its content shrank is still at its end; a reader's scroll up is one all the same (#1260)", () => {
  // a question comes: the live row goes, the browser pulls the view up to the end, and the line that counts the
  // questions takes its room from the view before the scroll is told
  const m = api.cmNew();
  api.cmScrolled(m, 76, 414, 338);
  api.cmScrolled(m, 44, 382, 264);
  assert.equal(m.following, true);
  api.cmScrolled(m, 353, 617, 264);
  api.cmScrolled(m, 300, 617, 264);
  assert.equal(m.following, false, "the reader's");
  api.cmScrolled(m, 310, 617, 200);
  assert.equal(m.following, false, "a shorter view brings nobody back to the end");
});

test("what the reader opens in the view moves nothing: it follows only while the end is in view", () => {
  const m = api.cmNew("web_a");
  api.cmStay(m, 0, 900, 400);
  assert.deepEqual([m.following, api.cmDownShown(m)], [false, true], "opened: the end is below");
  api.cmStay(m, 0, 400, 400);
  assert.deepEqual([m.following, api.cmDownShown(m)], [true, false], "closed: all of it is in view again");
});

test("the send button sends while the composer holds text; with none it stops a running call (#1245)", () => {
  assert.equal(api.cmSendAction("more", true), "send");
  assert.equal(api.cmSendAction("   ", true), "stop");
  assert.equal(api.cmSendAction("", false), "send");
});

// COST (#970): a small cost on each assistant row and the chat's running total in the head, both
// from the row's `attributes.cost`; an unpriced pass shows nothing
const costed = (id, usd, running) => ({ id, role: "assistant", head: "x", attributes: { cost: { usd, running: { usd: running, priced_passes: 1, unpriced_passes: 0 } } } });

test("a priced pass shows its cost, an unpriced one or a row with none shows nothing", () => {
  assert.equal(api.passCost(costed(5, 0.0123, 0.0123)), "$0.012");
  assert.equal(api.passCost(costed(5, 0.00042, 0.00042)), "$0.0004");
  assert.equal(api.passCost(costed(5, 2.5, 2.5)), "$2.50");
  assert.equal(api.passCost({ id: 5, attributes: { cost: { unpriced: true, running: { priced_passes: 0, unpriced_passes: 1 } } } }), "");
  assert.equal(api.passCost({ id: 5, attributes: {} }), "");
  assert.equal(api.passCost({ id: 5 }), "");
});

test("the head total follows the newest row that carries it and shows nothing while none was priced", () => {
  const m = api.cmNew("c");
  assert.equal(api.runningCost(m), "");
  api.cmSeen(m, [{ id: 3, role: "assistant", attributes: { cost: { unpriced: true, running: { priced_passes: 0, unpriced_passes: 1 } } } }], () => null);
  assert.equal(api.runningCost(m), "", "an unpriced chat is never $0");
  api.cmSeen(m, [costed(5, 0.01, 0.01), costed(9, 0.02, 0.03)], () => null);
  assert.equal(api.runningCost(m), "$0.030");
  api.cmSeen(m, [costed(4, 0.5, 0.5)], () => null);
  assert.equal(api.runningCost(m), "$0.030", "an older row read later does not move the total back");
  api.cmSeen(m, [costed(12, 0.02, 0.05)], () => null);
  assert.equal(api.runningCost(m), "$0.050");
});

// THE LINE UNDER THE CONVERSATION: what the chat runs on, how full its context is, what it used
const counted = (id, window, total) => ({ id, role: "assistant", head: "x", attributes: { window, used: { running: { total } } } });
const line = (m) => api.aboutParts(m).map((p) => [p.part, p.text]);

test("the line names the backend, the model, the context, the tokens and the cache hit", () => {
  const m = api.cmNew("c");
  assert.deepEqual(line(m), [], "nothing known, nothing shown");
  m.about = { backend: "openai_backend", model: "big-1", window: 131072 };
  assert.deepEqual(line(m), [["backend", "openai"], ["model", "big-1"]]);
  api.cmSeen(m, [counted(5, { prompt: 1000, cache_read: 9000, cache_write: 200 }, { prompt: 5000, completion: 2000, cache_read: 45000, cache_write: 0 })], () => null);
  assert.deepEqual(line(m), [["backend", "openai"], ["model", "big-1"], ["context", "context 10k of 131k"], ["tokens", "52k tokens"], ["cache", "cache 90%"]]);
  api.cmSeen(m, [counted(4, { prompt: 1 }, { prompt: 1, completion: 1 })], () => null);
  assert.equal(line(m)[3][1], "52k tokens", "an older row read later does not move it back");
});

test("a backend that does not say what its cache served shows no hit; a fork's copied rows are its parent's", () => {
  const m = api.cmNew("c");
  api.cmSeen(m, [counted(5, { prompt: 900 }, { prompt: 900, completion: 99 })], () => null);
  assert.deepEqual(line(m), [["context", "context 900"], ["tokens", "999 tokens"]]);
  const f = api.cmNew("c"), r = counted(5, { prompt: 900 }, { prompt: 900, completion: 99 });
  r.attributes.source = "lead";
  api.cmSeen(f, [r], () => null, "fork");
  assert.deepEqual(line(f), []);
});

test("counts are read in thousands, millions, billions and trillions, and whole in the title (#1503)", () => {
  assert.deepEqual([0, 999, 1000, 1234, 41233, 999499, 999500, 1250000, 32000000, 999499999, 999500000, 3998919269, 999500000000, 1234000000000, 2500000000000000].map(api.countText), ["0", "999", "1k", "1.2k", "41k", "999k", "1M", "1.3M", "32M", "999M", "1B", "4B", "1T", "1.2T", "2500T"]);
  const m = api.cmNew("c");
  api.cmSeen(m, [counted(5, { prompt: 900 }, { prompt: 3988603472, completion: 10315797 })], () => null);
  const t = api.aboutParts(m).find((x) => x.part === "tokens");
  assert.deepEqual([t.text, t.title], ["4B tokens", "tokens used since the chat began: 3\u202f988\u202f603\u202f472 in, 10\u202f315\u202f797 out"]);
});

test("a fork's head total is its own: the rows it was copied carry its parent's (#1321)", () => {
  const by = (source, r) => { r.attributes.source = source; return r; };
  const m = api.cmNew("web_a");
  api.cmSeen(m, [by("lead", costed(5, 0.01, 0.9))], () => null, "fork");
  assert.equal(api.runningCost(m), "", "the fork spent nothing yet");
  api.cmSeen(m, [by("fork", costed(9, 0.02, 0.02))], () => null, "fork");
  assert.equal(api.runningCost(m), "$0.020");
});

// WHAT THE CHAT'S OWN CALLS RUN (#1290): its jobs and monitors come from its own calls' replies,
// each kept with the agent the call went to; its job's end message, an `unmonitor`'s reply and the
// agent's own rows of them end them.
const reply = (target, verb, v) => ({ reply: { target, verb, text: typeof v === "string" ? v : JSON.stringify(v) } });

test("a start's reply runs a job on the agent it went to, a monitor's a monitor; an unmonitor's ends it, a job's end ends it and its monitors", () => {
  const m = api.cmNew("web_a");
  assert.equal(api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running", pty: false })]), true);
  assert.equal(api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running", pty: false })]), false, "read again: nothing new");
  api.cmRan(m, [reply("box", "start", { job_id: 8, status: "running", pty: true }), reply("shell", "monitor", { monitor_id: 9, job_id: 7, notify: "lead", match: "ERROR", label: null })]);
  assert.deepEqual({ ...m.jobs }, { 7: "shell", 8: "box" });
  assert.deepEqual(m.monitors[9], { target: "shell", job: 7, row: { monitor_id: 9, job_id: 7, notify: "lead", match: "ERROR", label: null } });
  assert.equal(api.runsText(m), "2 jobs \u00b7 1 monitor");
  assert.equal(api.cmRan(m, [reply("box", "unmonitor", { unmonitored: true, monitor_id: 9 })]), false, "another agent's unmonitor ends no monitor of shell's");
  api.cmRan(m, [reply("shell", "monitor", { monitor_id: 10, job_id: 8 }), reply("shell", "unmonitor", { unmonitored: true, monitor_id: 10 })]);
  assert.deepEqual(Object.keys(m.monitors), ["9"], "monitor 10 ended by its unmonitor");
  assert.equal(api.cmRan(m, [{ ended: 7 }]), true);
  assert.deepEqual([{ ...m.jobs }, { ...m.monitors }], [{ 8: "box" }, {}], "job 7 ended, and its monitor with it");
  assert.equal(api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running" })]), false, "an id known ended is never counted again");
  assert.equal(api.runsText(m), "1 job");
});

test("no job from a reply that names none running, another verb's reply, a reply with no agent or not JSON", () => {
  const m = api.cmNew("web_a");
  const facts = [
    reply("shell", "run", { job_id: 3, status: "done", exit_code: 0, lines: [] }),
    reply("shell", "start", { job_id: 4, status: "ended", pty: false }),
    reply("shell", "start", { error: "not allowed" }),
    reply("shell", "status", { jobs: [{ job_id: 5, status: "running" }] }),
    reply("shell", "tail", { job_id: 6, status: "running" }),
    reply("", "start", { job_id: 7, status: "running" }),
    reply("shell", "start", "{cut"),
    reply("shell", "monitor", { error: "no running job" }),
  ];
  assert.equal(api.cmRan(m, facts), false);
  assert.equal(api.runsText(m), "");
});

test("the agent's own rows: a job whose row says it ended ends, a monitor its list lacks or holds dead ends; a refusal ends nothing", () => {
  const m = api.cmNew("web_a");
  api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running" }), reply("shell", "start", { job_id: 8, status: "running" }), reply("shell", "monitor", { monitor_id: 9, job_id: 8 }), reply("shell", "monitor", { monitor_id: 10, job_id: 8 }), reply("box", "monitor", { monitor_id: 11, job_id: 1 })]);
  const row7 = { job_id: 7, status: "running", command: "sleep", args: ["30"] };
  assert.deepEqual(api.cmJobRow(m, 7, { jobs: [row7] }), row7);
  assert.equal(api.cmJobRow(m, 7, { error: "no line", reason: "unauthorized" }), null);
  assert.equal(api.cmJobRow(m, 7, { jobs: [{ job_id: 6, status: "done" }] }), null, "another job's row");
  assert.deepEqual(Object.keys(m.jobs), ["7", "8"], "nothing ended yet");
  api.cmJobRow(m, 7, { jobs: [{ job_id: 7, status: "done", exit_code: 0 }] });
  assert.deepEqual(Object.keys(m.jobs), ["8"], "job 7's row says it ended (its end message never came)");
  assert.deepEqual(api.cmMonitorRows(m, "shell", { error: "no line" }), {}, "a refusal");
  assert.equal(Object.keys(m.monitors).length, 3);
  const rows = api.cmMonitorRows(m, "shell", { monitors: [{ monitor_id: 9, job_id: 8, status: "running", match: "x" }, { monitor_id: 10, job_id: 8, status: "dead", error: "refused" }, { monitor_id: 11, job_id: 1, status: "running" }] });
  assert.deepEqual(Object.keys(rows), ["9"], "only the chat's own, filed on this agent");
  assert.deepEqual(Object.keys(m.monitors), ["9", "11"], "10 is dead; 11 is box's, not read here");
  api.cmMonitorRows(m, "box", { monitors: [] });
  assert.deepEqual(Object.keys(m.monitors), ["9"], "box's list lacks 11: it ended");
});

test("the head's count, and the opened list's lines: the rows read, else what the reply said", () => {
  const m = api.cmNew("web_a");
  assert.equal(api.runsText(m), "");
  api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running" }), reply("shell", "start", { job_id: 8, status: "running" }), reply("shell", "monitor", { monitor_id: 9, job_id: 7, match: "ERROR", label: "build" })]);
  assert.equal(api.runsText(m), "2 jobs \u00b7 1 monitor");
  const j7 = { job_id: 7, status: "running", started_at: 100, command: "cargo", args: ["build", "-q"], last_line: "  Compiling\tfoo " };
  assert.deepEqual(api.runsLines(m, { 7: j7 }, {}, 280), [
    "job 7 on shell \u00b7 cargo build -q \u00b7 3m \u00b7 running \u00b7 Compiling foo",
    "job 8 on shell \u00b7 running",
    "monitor 9 on shell \u00b7 job 7 \u00b7 match 'ERROR' \u00b7 build",
  ]);
  assert.equal(api.monitorLine("shell", { monitor_id: 4, job_id: 7, match: null }), "monitor 4 on shell \u00b7 job 7 \u00b7 every line");
  assert.equal(api.runText(42), "42s");
  assert.equal(api.runText(185), "3m");
  assert.equal(api.runText(3900), "1h 5m");
  assert.equal(api.runText(200000), "2d");
});

test("the agent holds no such job (a restart emptied its table): that job ended; another job's or a refusal ends nothing", () => {
  const m = api.cmNew("web_a");
  api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running" }), reply("shell", "monitor", { monitor_id: 9, job_id: 7 })]);
  assert.equal(api.cmJobRow(m, 7, { error: "no line", reason: "unauthorized" }), null);
  assert.equal(api.cmJobRow(m, 7, { error: "no job 8", reason: "not_found", job_id: 8 }), null);
  assert.equal(api.runsText(m), "1 job \u00b7 1 monitor", "nothing ended yet");
  assert.equal(api.cmJobRow(m, 7, { error: "no job 7", reason: "not_found", job_id: 7 }), null);
  assert.equal(api.runsText(m), "", "job 7 ended, and its monitor with it");
  assert.equal(api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running" })]), false, "never counted again");
});

test("a monitor filed on a job that already ended is not counted", () => {
  const m = api.cmNew("web_a");
  api.cmRan(m, [reply("shell", "start", { job_id: 7, status: "running" }), { ended: 7 }]);
  assert.equal(api.cmRan(m, [reply("shell", "monitor", { monitor_id: 9, job_id: 7 })]), false);
  assert.equal(api.runsText(m), "");
});

test("a message waits while a call runs that began before it was stored; one press cuts that call, once (#1354)", () => {
  const m = api.cmNew("web_a");
  assert.equal(api.cmWaits(m, 5), false, "no call runs");
  assert.equal(api.cmCuts(m), false, "nothing to cut");
  api.cmRuns(m, 10.5);
  assert.deepEqual([api.cmWaits(m, 10.4), api.cmWaits(m, 10.6), api.cmWaits(m, undefined)], [false, true, false]);
  assert.deepEqual([api.cmCuts(m), api.cmCuts(m)], [true, false], "a second press cuts nothing");
  api.cmRuns(m, 12);
  assert.equal(api.cmWaits(m, 10.6), false, "the next call has read it");
  assert.equal(api.cmCuts(m), true, "and can be cut by a later message's press");
  api.cmLost(m);
  assert.equal(api.cmWaits(m, 13), false, "after a reconnect nothing is known until the status is read");
});

// BACK TO A MESSAGE (#1355)
// the chat's whole rows after two exchanges (1..4), a rewind to row 2 (fold 5 over 3, 4) and a new exchange (7, 8)
const fold = (id, refs, body = "anything") => ({ id, role: "user", kind: "fold", refs, body, content: "[fold " + id + "] " + body });
const view = (why, ids) => ({ id: 0, kind: "view", why, ids: ids.map((id) => ({ id, res: "full" })) });
const hist = (...ids) => ids.map((id) => (typeof id === "number" ? row(id, id % 2 ? "user" : "assistant", "m" + id) : id));

test("a rewind is known by the view row stored with its fold, never by the fold's words (#1355)", () => {
  // made by `context_fold`, and the view ends with it: everything after row 2 was folded
  const rewind = api.foldsOf([fold(5, [3, 4], "any words"), view("context_fold", [1, 2, 5])]);
  assert.deepEqual(rewind.get(5), { refs: [3, 4], aside: true });
  // the same words in a fold a pass made by itself: a summary, no rewind
  const auto = api.foldsOf([fold(5, [1, 2], api.REWIND_TEXT), view("fold", [5, 3, 4])]);
  assert.equal(auto.get(5).aside, false, "the rewind's own text makes no rewind");
  // a pass's own fold that ends its view is none either
  assert.equal(api.foldsOf([fold(5, [3, 4]), view("fold", [1, 2, 5])]).get(5).aside, false);
  // `context_fold` over a middle range: rows stand after the fold
  assert.equal(api.foldsOf([fold(5, [2, 3]), view("context_fold", [1, 5, 4])]).get(5).aside, false);
  // only the view stored with the fold tells: a later one that ends with it says nothing of it
  const later = api.foldsOf([fold(5, [3, 4]), view("fold", [1, 2, 5]), fold(6, [1]), view("context_fold", [6, 2, 5])]);
  assert.deepEqual([later.get(5).aside, later.get(6).aside], [false, false]);
  // a fold with no view row read after it is a fold like any other
  assert.equal(api.foldsOf([fold(5, [3, 4])]).get(5).aside, false);
});

test("the rows a rewind set aside leave the transcript; one line stands where they stood (#1355)", () => {
  const f5 = fold(5, [3, 4]);
  const folds = api.foldsOf([f5, view("context_fold", [1, 2, 5])]);
  const drawn = api.rewound(hist(1, 2, 3, 4, f5, 7, 8), folds);
  assert.deepEqual(drawn.map((r) => r.id), [1, 2, 5, 7, 8]);
  assert.deepEqual(drawn[2], { id: 5, kind: "aside", n: 2 });
  assert.equal(api.asideText(2, false), "2 rows set aside · show");
  assert.equal(api.asideText(1, true), "1 row set aside · hide");
  // a second rewind, to row 1: its fold 9 holds row 2, the first rewind's fold and the rows after it
  const f9 = fold(9, [2, 5, 7, 8]);
  const twice = api.foldsOf([f5, view("context_fold", [1, 2, 5]), f9, view("context_fold", [1, 9])]);
  const again = api.rewound(hist(1, 2, 3, 4, f5, 7, 8, f9, 11), twice);
  assert.deepEqual(again, [row(1, "user", "m1"), { id: 9, kind: "aside", n: 5 }, row(11, "user", "m11")], "one line for both, five rows behind it");
  // inside the second, the first is a line of its own: the members of fold 9, as `history {fold: 9}` gives them
  const inner = new Map(twice);
  inner.delete(9);
  assert.deepEqual(api.rewound(hist(2, f5, 7, 8), inner).map((r) => r.kind || r.id), [2, "aside", 7, 8]);
  // a fold that is no rewind stays a row, and its members stay drawn
  const auto = api.foldsOf([f5, view("fold", [1, 2, 5])]);
  assert.equal(api.rewound(hist(1, 2, 3, 4, f5), auto).length, 5);
});

test("a rewind folds from the first row of the model's view after the message (#1355)", () => {
  const none = new Map();
  assert.deepEqual(api.rewindFrom(hist(1, 2, 3, 4), none, 2), { tries: [3] });
  assert.deepEqual(api.rewindFrom(hist(1, 2, 3, 4), none, 4), { tries: [] }, "nothing comes after the last row");
  assert.equal(api.rewindFrom(hist(1, 2, 3, 4), none, 9), null, "a row that is not among them");
  // a card is no row of the view
  assert.deepEqual(api.rewindFrom([row(1, "user", "a"), { id: 2, kind: "embed", head: "x" }, row(3, "assistant", "b")], none, 1), { tries: [3] });
  // an answer asked again may have left the view: the row after it is the next to try
  const asked = [row(1, "user", "a"), { id: 2, role: "assistant", kind: "attempt", head: "no call" }, { id: 3, role: "user", kind: "attempt", head: "again" }, row(4, "assistant", "b")];
  assert.deepEqual(api.rewindFrom(asked, none, 1), { tries: [2, 3, 4] });
  // back to a row before an earlier rewind: the first row after it; the fold is taken whole by the range
  const f5 = fold(5, [3, 4]);
  const folds = api.foldsOf([f5, view("context_fold", [1, 2, 5])]);
  assert.deepEqual(api.rewindFrom(hist(1, 2, 3, 4, f5, 7, 8), folds, 1), { tries: [2] });
  // back to the row the earlier rewind went to: from that rewind's fold
  assert.deepEqual(api.rewindFrom(hist(1, 2, 3, 4, f5, 7, 8), folds, 2), { tries: [5] });
});

test("a message the model reads only inside a fold is no point; the nearest ones are named (#1355)", () => {
  // a summary (fold 6) stands for rows 2, 3, 4 in the model's view
  const f6 = fold(6, [2, 3, 4]);
  const folds = api.foldsOf([f6, view("fold", [1, 6, 5])]);
  const rows = hist(1, 2, 3, 4, 5, f6, 7);
  assert.deepEqual(api.rewindFrom(rows, folds, 3), { inside: 6, before: 1, last: 4 });
  assert.deepEqual(api.rewindFrom(rows, folds, 4), { tries: [5] }, "the fold's last row is a point: the view after the fold");
  const said = (id) => api.rowSaid(rows.find((r) => r.id === id));
  assert.equal(
    api.rewindInside(api.rewindFrom(rows, folds, 3), said),
    "✕ this message is inside a summary the model reads in its place (fold 6), so the conversation cannot go back to it. The nearest messages it can go back to: “m1” before it, or “m4”, the last one in it.",
  );
  // nothing before the fold, and nothing after it: no point is named on that side
  const all = api.foldsOf([fold(6, [1, 2]), view("fold", [6])]);
  assert.deepEqual(api.rewindFrom(hist(1, 2), all, 1), { inside: 6, before: null, last: null });
  assert.equal(api.rowSaid({ head: "a\n b " + "x".repeat(80) }).length, 61, "one line, cut");
});

test("a glide takes a part of the way each frame, whatever the frames' pace, and ends at its place", () => {
  const one = api.cmGlide(100, 32), two = api.cmGlide(api.cmGlide(100, 16), 16);
  assert.ok(Math.abs(one - two) < 1e-9 && one > 60 && one < 80, String(one));
  assert.equal(api.cmGlide(0.5, 16), 0, "the last half pixel at once");
  assert.ok(api.cmGlide(-100, 16) > -100 && api.cmGlide(-100, 16) < 0);
  assert.equal(api.cmGlideFrom(900, 1000, 400), 900);
  assert.equal(api.cmGlideFrom(0, 5000, 400), 4600, "never more than one view");
});

test("a row that moved is drawn from where it was; not where that would make the chat longer, nor over a whole view", () => {
  assert.equal(api.cmMoved(0, 100, 130, 0, 400), -30, "pushed down by 30: drawn 30 above its place");
  assert.equal(api.cmMoved(-10, 100, 130, 0, 400), -40, "on its way still: from where it is drawn");
  assert.equal(api.cmMoved(0, 130, 100, 50, 400), 30, "moved up, with content enough below it");
  assert.equal(api.cmMoved(0, 130, 100, 10, 400), 0);
  assert.equal(api.cmMoved(0, 0, 900, 0, 400), 0);
  assert.equal(api.cmMoved(0, 100, 100, 0, 400), 0);
});

test("sentOrder: rows stand as the kernel sends them: an answer after what its request read, then what came meanwhile (#1520)", () => {
  const u = (id, kind = "user") => ({ id, role: "user", kind }), a = (id, parent, kind = "assistant") => ({ id, role: "assistant", kind, parent });
  const order = (...rows) => api.sentOrder(rows).map((r) => r.id);
  assert.deepEqual(order(u(1), u(2), u(3), a(4, 3)), [1, 2, 3, 4]);
  assert.deepEqual(order(u(1), u(2), a(3, 1)), [1, 3, 2]);
  assert.deepEqual(order(u(1), u(2), u(3, "recall"), a(4, 1)), [1, 3, 4, 2], "what the answer itself put there stays with it");
  assert.deepEqual(order(u(1), u(2, "reply"), u(3, "late"), a(4, 1), u(5)), [1, 4, 2, 3, 5]);
});

test("cmJoined: the held rows and the new ones, or null where what is held may be wrong (#1520)", () => {
  const u = (id, kind = "user") => ({ id, role: "user", kind });
  const held = { rows: [u(3), u(4)], total: 4 };
  const join = (rows, total, more = {}, keep = 300) => api.cmJoined(held, { rows, total, next: null, ...more }, keep);
  assert.equal(join([], 4), held, "nothing came");
  assert.deepEqual(join([u(5)], 5), { rows: [u(3), u(4), u(5)], total: 5 });
  assert.deepEqual(join([u(5)], 5, {}, 2), { rows: [u(4), u(5)], total: 5 }, "the newest it keeps");
  assert.equal(join([u(5)], 6), null, "a row was missed");
  assert.equal(join([], 2), null, "another store");
  assert.equal(join([u(5)], 5, { next: 5 }), null, "more to read");
  assert.equal(join([u(5, "fold")], 5), null);
  assert.equal(join([u(5, "clear")], 5), null);
  assert.equal(join([{ role: "user" }], 5), null, "no id");
  assert.equal(join([{ id: 5, role: "assistant", kind: "assistant", parent: 1 }], 5), null, "its place is above the rows held");
  assert.equal(api.cmJoined(held, null, 300), null, "the read failed");
  assert.equal(api.cmJoined(null, { rows: [], total: 0 }, 300), null);
});
