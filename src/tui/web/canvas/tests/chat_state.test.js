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
  api.cmPhase(m, "tool_calling");
  api.cmTool(m, { target: "files", verb: "read" });
  assert.equal(api.cmStatus(m), "calling files read…");
  api.cmTool(m, { target: "files", verb: "read", reply: "ok" });
  assert.equal(api.cmStatus(m), "using tools…", "the call is over, the pass still runs");
  api.cmPhase(m, "done", "ok");
  assert.equal(api.cmStatus(m), "", "the reply came: no row");
  m["asks"] = 1;
  assert.equal(api.cmStatus(m), "asks you");
  m["asks"] = 0;
  api.cmTool(m, { target: "shell", verb: "run", reply: '{"job_id":12,"status":"running"}' });
  assert.equal(api.cmStatus(m), "waiting on job 12");
  api.cmSeen(m, [row(30, "user", '[exec job 12 ended] {"job_id":12}')], texts);
  assert.equal(api.cmStatus(m), "", "its end message is stored: the wait is over");
});

test("a finished job's reply starts no wait", () => {
  const m = api.cmNew("web_a");
  api.cmTool(m, { target: "shell", verb: "run", reply: '{"job_id":3,"status":"done","exit_code":0}' });
  api.cmTool(m, { target: "files", verb: "read", reply: "plain text" });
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

// THE CHAT'S JOBS AND MONITORS (#1290): read from the exec agents its lines may start jobs on; each
// row names its `starter`, and only this chat's own count.
test("the holders of a chat's jobs: the agents its call lines may start, run or monitor on", () => {
  const can = {
    shell: { call: ["start", "status"] },
    runner: { call: ["run"] },
    watcher: { call: ["monitor"] },
    anything: { call: "*" },
    memory: { call: ["append", "read"] },
    $parent: { call: ["start"] },
    "@root": { call: ["send"] },
  };
  assert.deepEqual(api.holdTargets(can), ["shell", "runner", "watcher", "anything"]);
  assert.deepEqual(api.holdTargets(null), []);
  assert.deepEqual(api.holdTargets(["shell"]), []);
});

test("a holder's rows: this chat's live pipe jobs and running monitors only; no job table holds none", () => {
  const status = {
    jobs: [
      { job_id: 1, status: "running", starter: "lead", pty: false },
      { job_id: 2, status: "stopping", starter: "lead", pty: false },
      { job_id: 3, status: "done", starter: "lead", pty: false },
      { job_id: 4, status: "running", starter: "other", pty: false },
      { job_id: 5, status: "running", starter: null, pty: false },
      { job_id: 6, status: "running", starter: "lead", pty: true },
    ],
  };
  assert.deepEqual(api.heldJobs("lead", status).map((j) => j.job_id), [1, 2]);
  assert.equal(api.heldJobs("lead", { error: "no line" }), null, "a refusal is no job table");
  assert.equal(api.heldJobs("lead", { current: null }), null, "another bundle's status");
  const mons = { monitors: [
    { monitor_id: 9, job_id: 1, starter: "lead", status: "running" },
    { monitor_id: 10, job_id: 1, starter: "lead", status: "dead" },
    { monitor_id: 11, job_id: 4, starter: "other", status: "running" },
  ] };
  assert.deepEqual(api.heldMonitors("lead", mons).map((x) => x.monitor_id), [9]);
  assert.deepEqual(api.heldMonitors("lead", { error: "no line" }), []);
});

test("the head's count, and the opened list's lines", () => {
  assert.equal(api.heldText(0, 0), "");
  assert.equal(api.heldText(1, 0), "1 job");
  assert.equal(api.heldText(2, 1), "2 jobs \u00b7 1 monitor");
  assert.equal(api.heldText(0, 3), "3 monitors");
  assert.equal(api.runText(42), "42s");
  assert.equal(api.runText(185), "3m");
  assert.equal(api.runText(3900), "1h 5m");
  assert.equal(api.runText(200000), "2d");
  const j = { job_id: 7, status: "running", started_at: 100, command: "cargo", args: ["build", "-q"], last_line: "  Compiling\tfoo " };
  assert.equal(api.jobLine("shell", j, 280), "job 7 on shell \u00b7 cargo build -q \u00b7 3m \u00b7 running \u00b7 Compiling foo");
  assert.equal(api.jobLine("shell", { job_id: 8, status: "running" }, 0), "job 8 on shell \u00b7 running", "a short row: what it has");
  assert.equal(api.monitorLine("shell", { monitor_id: 3, job_id: 7, match: "ERROR", label: "build" }), "monitor 3 on shell \u00b7 job 7 \u00b7 match 'ERROR' \u00b7 build");
  assert.equal(api.monitorLine("shell", { monitor_id: 4, job_id: 7, match: null }), "monitor 4 on shell \u00b7 job 7 \u00b7 every line");
});

test("what reads a holder again: a job started or ended, a monitor filed, ended or dead; never an output line, a call's copy or a refusal", () => {
  for (const t of ["job_started", "job_done", "monitor", "unmonitor", "monitor_dead"]) assert.equal(api.holdHeard({ type: t }), true, t);
  for (const t of ["progress", "status", "monitors", "start", "output"]) assert.equal(api.holdHeard({ type: t }), false, t);
  assert.equal(api.holdHeard({ type: "job_done", error: "refused" }), false);
  assert.equal(api.holdHeard(null), false);
});
