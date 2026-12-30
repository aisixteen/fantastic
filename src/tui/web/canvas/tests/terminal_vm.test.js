import { test } from "node:test";
import assert from "node:assert/strict";
import { signal } from "../src/client/vm.js";
import { skinShown } from "./skin_stock.js";
import { TerminalVM, lastShape, rendererOf, termLook } from "../src/bundles/terminal_view/terminal_vm.js";
import { fakeAgent, fakeClock, fakeKernel, flush } from "./testkit.js";

// THE TERMINAL'S VIEW-MODEL (#1100): the job it draws, the flow control, the keys in order, the
// ▶ and the re-attach, the renderer choice and the skin's look. No DOM, no xterm: the screen is a
// recorder.

const CHROME = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";
const GTK = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";

function make({ replies = {}, placed = { start: false, argv: [] }, ua = CHROME, choice = "auto" } = {}) {
  const kernel = fakeKernel({ replies });
  const clock = fakeClock();
  const skin = skinShown();
  const chosen = signal(choice);
  const changed = new Set();
  const gone = [];
  const reconnects = new Set();
  const env = {
    skin,
    choice: () => chosen.value,
    onChoice: (fn) => {
      changed.add(fn);
      return () => changed.delete(fn);
    },
    ended: (id) => gone.push(id),
    onReconnect: (fn) => {
      reconnects.add(fn);
      return () => reconnects.delete(fn);
    },
  };
  const written = [];
  const acks = [];
  const screen = {
    write: (d, done) => {
      written.push(d);
      acks.push(done);
    },
    reset: () => written.push("<reset>"),
  };
  const vm = new TerminalVM({ agent: fakeAgent(kernel, "t1"), id: "t1", env, screen, placed, where: { shell: null, ua }, size: { cols: 100, rows: 30 }, clock });
  return {
    kernel,
    clock,
    vm,
    skin,
    written,
    acks,
    gone,
    reconnects,
    pick: (c) => {
      chosen.value = c;
      for (const fn of [...changed]) fn();
    },
  };
}

const RUNNING = { jobs: [{ job_id: 7, pty: true, status: "running" }] };
const sent = (k, type) => k.sent("t1", type).map(({ type: _t, ...rest }) => rest);

test("attaching to a live PTY job: it is resized, its ring replayed, the program asked to redraw, the size restored", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "ring" }, resize: {} } });
  const done = t.vm.open();
  await flush();
  await flush();
  t.clock.tick(300);
  await done;
  assert.equal(t.vm.job.value, 7);
  assert.equal(t.vm.status.value, "running");
  assert.deepEqual(sent(t.kernel, "resize"), [
    { job_id: 7, cols: 100, rows: 30 },
    { job_id: 7, cols: 100, rows: 29 },
    { job_id: 7, cols: 100, rows: 30 },
  ]);
  assert.deepEqual(t.written, ["ring"]);
  assert.equal(sent(t.kernel, "start").length, 0, "a live job is never started again");
});

test("nothing starts on its own: a cell placed just now starts its program, any other waits STOPPED", async () => {
  const placed = make({ replies: { status: { jobs: [] }, start: { job_id: 3 } }, placed: { start: true, argv: ["htop", "-d", "5"] } });
  await placed.vm.open();
  assert.deepEqual(sent(placed.kernel, "start"), [{ command: "htop", args: ["-d", "5"], pty: { cols: 100, rows: 30 } }]);
  assert.equal(placed.vm.job.value, 3);

  const idle = make({ replies: { status: { jobs: [] }, start: { job_id: 3 } }, placed: { start: false, argv: [] } });
  await idle.vm.open();
  assert.equal(idle.vm.status.value, "stopped");
  assert.equal(sent(idle.kernel, "start").length, 0);
  assert.equal(idle.vm.shape.value.overlay.hidden, false);
  await idle.vm.start(false);
  assert.deepEqual(sent(idle.kernel, "start"), [{ pty: { cols: 100, rows: 30 } }], "no argv: the login shell");
  assert.equal(idle.vm.status.value, "running");
  assert.equal(idle.vm.shape.value.overlay.hidden, true);
});

test("a start that is refused is said in the terminal, and the overlay stays", async () => {
  const t = make({ replies: { status: { jobs: [] }, start: { error: "no pty" } }, placed: { start: false, argv: ["zsh"] } });
  await t.vm.open();
  await t.vm.start(false);
  assert.deepEqual(t.written, ["<reset>", "\r\n[zsh did not start: no pty]\r\n"]);
  assert.equal(t.vm.status.value, "stopped");
});

test("output of the job is drawn and acked per 5000 chars; another job's frames are not", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "R" }, resize: {}, ack: {} } });
  const open = t.vm.open();
  await flush();
  await flush();
  t.clock.tick(300);
  await open;
  t.kernel.emit("t1", { type: "output", job_id: 8, data: "other" });
  assert.deepEqual(t.written, ["R"], "a frame of another job");
  t.kernel.emit("t1", { type: "output", job_id: 7, data: "x".repeat(4000) });
  assert.equal(t.written.length, 2);
  t.acks.at(-1)();
  assert.equal(t.kernel.sent("t1", "ack").length, 0);
  t.kernel.emit("t1", { type: "output", job_id: 7, data: "y".repeat(2000) });
  t.acks.at(-1)();
  assert.deepEqual(sent(t.kernel, "ack"), [{ job_id: 7, chars: 5000 }]);
});

test("off screen the output is held and acked; back on screen it is written in one go", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "R" }, resize: {}, ack: {} } });
  const open = t.vm.open();
  await flush();
  await flush();
  t.clock.tick(300);
  await open;
  t.vm.visible(false);
  t.kernel.emit("t1", { type: "output", job_id: 7, data: "a".repeat(6000) });
  t.kernel.emit("t1", { type: "output", job_id: 7, data: "b" });
  assert.deepEqual(t.written, ["R"], "held");
  assert.deepEqual(sent(t.kernel, "ack"), [{ job_id: 7, chars: 5000 }], "its chars are acked as they come, up to the cap");
  t.vm.visible(true);
  assert.equal(t.written.length, 2);
  assert.equal(t.written[1].length, 6001);
});

test("keys go in order, one write at a time; what is typed meanwhile goes next, whole", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "R" }, resize: {} } });
  const open = t.vm.open();
  await flush();
  await flush();
  t.clock.tick(300);
  await open;
  t.vm.input("l");
  t.vm.input("s");
  t.vm.input("\r");
  assert.deepEqual(sent(t.kernel, "write"), [{ job_id: 7, data: "l" }]);
  t.kernel.resolve("write", {});
  await flush();
  assert.deepEqual(sent(t.kernel, "write"), [
    { job_id: 7, data: "l" },
    { job_id: 7, data: "s\r" },
  ]);
});

test("a job's end stops the terminal, says STOPPED and closes the cell; the last command stays for ▶", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "R" }, resize: {}, write: {} } });
  const open = t.vm.open();
  await flush();
  await flush();
  t.clock.tick(300);
  await open;
  t.kernel.emit("t1", { type: "last_cmd", cmd: "cargo   test  -p x" });
  assert.deepEqual(t.vm.shape.value.bar, { hidden: false, text: "cargo test -p x", title: "cargo   test  -p x" });
  t.kernel.emit("t1", { type: "job_done", job_id: 7 });
  assert.equal(t.vm.job.value, undefined);
  assert.equal(t.vm.status.value, "stopped");
  assert.deepEqual(t.gone, ["t1"]);
  assert.deepEqual(t.vm.shape.value.overlay, { hidden: false, againHidden: false, againText: "▶ run cargo test -p x", againTitle: "cargo   test  -p x" });
});

test("frames that land while an attach runs are held and drawn after it, not before", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "R" }, resize: {} } });
  const open = t.vm.open();
  t.kernel.emit("t1", { type: "output", job_id: 7, data: "early" });
  assert.deepEqual(t.written, [], "nothing drawn before the attach knows its job");
  await flush();
  await flush();
  assert.equal(t.written.includes("early"), false, "still attaching: held");
  t.clock.tick(300);
  await open;
  assert.deepEqual(t.written, ["R", "early"]);
});

test("a frame that is in the replay already is not drawn or acked again; the one after it is", async () => {
  const [before, after] = ["a".repeat(5000), "b".repeat(5000)];
  const t = make({ replies: { status: RUNNING, output: { output: `ring ${before}` }, resize: {}, ack: {} } });
  const open = t.vm.open();
  t.kernel.emit("t1", { type: "output", job_id: 7, data: before });
  t.kernel.emit("t1", { type: "output", job_id: 7, data: after });
  await flush();
  await flush();
  t.clock.tick(300);
  await open;
  assert.deepEqual(t.written, [`ring ${before}`, after]);
  for (const done of t.acks) done?.();
  assert.deepEqual(sent(t.kernel, "ack"), [{ job_id: 7, chars: 5000 }], "the replayed chars are owed no more");
});

test("the socket coming back attaches again: the screen is cleared, and the job found anew", async () => {
  const t = make({ replies: { status: { jobs: [] }, start: { job_id: 3 } }, placed: { start: true, argv: [] } });
  await t.vm.open();
  assert.equal(t.reconnects.size, 1);
  assert.equal(t.vm.job.value, 3);
  for (const fn of t.reconnects) fn();
  await flush();
  assert.equal(t.written[0], "<reset>");
  assert.equal(t.vm.status.value, "stopped", "no live job on the new socket: STOPPED");
});

test("the socket coming back while the first attach still runs attaches again: what the job printed meanwhile is drawn", async () => {
  const ring = { output: "before" };
  const t = make({ replies: { status: RUNNING, output: () => ({ ...ring }), resize: {} } });
  const open = t.vm.open();
  await flush();
  await flush();
  assert.deepEqual(t.written, ["before"], "the replay is drawn, the program's redraw still awaited");
  // the socket drops here; the job prints on, unheard; the socket is back
  ring.output = "before, and meanwhile";
  for (const fn of t.reconnects) fn();
  t.clock.tick(300);
  await open;
  await flush();
  await flush();
  assert.deepEqual(t.written, ["before", "<reset>", "before, and meanwhile"]);
});

test("resize is sent for the job, and remembered for the next start; an image paste says its refusal", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "R" }, resize: {}, paste_image: { error: "too big" } } });
  const open = t.vm.open();
  await flush();
  await flush();
  t.clock.tick(300);
  await open;
  t.vm.resize(120, 40);
  assert.deepEqual(t.vm.size.value, { cols: 120, rows: 40 });
  assert.deepEqual(sent(t.kernel, "resize").at(-1), { job_id: 7, cols: 120, rows: 40 });
  await t.vm.pasteImage("image/png", new Uint8Array([1]));
  assert.deepEqual(t.written, ["R", "\r\n[image paste failed: too big]\r\n"]);
});

test("the renderer follows the choice: auto is DOM in WebKitGTK, webgl elsewhere; a bad value is an error, and a change is live", () => {
  assert.deepEqual(rendererOf("auto", { shell: null, ua: GTK }), { mode: "dom", why: "auto: the user agent is WebKitGTK's" });
  assert.deepEqual(rendererOf("dom", { shell: null, ua: CHROME }), { mode: "dom", why: "set: dom" });
  assert.deepEqual(rendererOf("canvas", { shell: null, ua: CHROME }), { error: "terminal_renderer: canvas is not auto, webgl or dom" });
  const t = make({ choice: undefined });
  assert.equal(t.vm.choice.value, "auto", "no choice: auto");
  assert.deepEqual(t.vm.renderer.value, { mode: "webgl", why: "auto: not WebKitGTK" });
  t.pick("dom");
  assert.deepEqual(t.vm.renderer.value, { mode: "dom", why: "set: dom" });
});

test("the look follows the skin", () => {
  const t = make();
  const night = t.vm.look.value;
  assert.equal(night.theme.background, termLook(t.skin.skin.value).theme.background);
  assert.equal(t.skin.pick("day"), null);
  assert.notDeepEqual(t.vm.look.value.theme, night.theme);
});

test("the bar and the overlay: nothing for no command; a program with argv has no run-again button", () => {
  assert.deepEqual(lastShape({ cmd: null, stopped: false }, []), {
    bar: { hidden: true, text: "", title: "" },
    overlay: { hidden: true, againHidden: true, againText: "", againTitle: "" },
  });
  assert.equal(lastShape({ cmd: "ls", stopped: true }, ["claude"]).overlay.againHidden, true);
  assert.equal(lastShape({ cmd: "ls", stopped: true }, []).overlay.againHidden, false);
});

test("disposing ends the watches", () => {
  const t = make();
  assert.equal(t.kernel.watching("t1"), 1);
  t.vm.dispose();
  assert.equal(t.kernel.watching("t1"), 0);
});

test("▶ does nothing while the job runs", async () => {
  const t = make({ replies: { status: RUNNING, output: { output: "R" }, resize: {} } });
  const open = t.vm.open();
  await flush();
  await flush();
  t.clock.tick(300);
  await open;
  await t.vm.start(false);
  assert.equal(sent(t.kernel, "start").length, 0);
});
