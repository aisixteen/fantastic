import { test } from "node:test";
import assert from "node:assert/strict";
import { signal } from "../src/client/vm.js";
import { mountFileHistory } from "../src/bundles/canvas/opened_file.js";
import { FILE_ENTRY, hostOpenOf, openedBar, pathAsk } from "../src/bundles/canvas/canvas_state.js";

// THE BROWSER'S OWN BACK AND THE OPENED FILE (#1374): one history entry while a file is open, over a fake window
// whose `back()` lands later, as a browser's does (`land()` delivers the `popstate`).

function win(entries = [null], at = 0) {
  const ears = new Set();
  const pending = [];
  const w = {
    entries,
    get at() {
      return at;
    },
    history: {
      get state() {
        return entries[at];
      },
      pushState(state) {
        entries.splice(at + 1, entries.length, state);
        at++;
      },
      back() {
        pending.push(-1);
      },
    },
    addEventListener: (name, fn) => name === "popstate" && ears.add(fn),
    removeEventListener: (_name, fn) => ears.delete(fn),
    /** every step asked for lands, each with its `popstate` */
    land() {
      while (pending.length > 0) w.go(pending.shift());
    },
    /** the person's own Back (-1) or Forward (1) */
    go(by) {
      if (at + by < 0 || at + by >= entries.length) return;
      at += by;
      for (const fn of [...ears]) fn({});
    },
    pending,
  };
  return w;
}
const FILE = { [FILE_ENTRY]: true };
function page(w) {
  const opened = signal(null);
  const closed = [];
  const vm = { opened, back: () => (closed.push("back"), (opened.value = null), true) };
  const off = mountFileHistory(w, vm);
  return { opened, closed, off };
}

test("a file opened pushes one entry; another opened in its place keeps that one", () => {
  const w = win();
  const p = page(w);
  assert.deepEqual(w.entries, [null]);
  p.opened.value = { path: "a.png" };
  assert.deepEqual([w.entries, w.at], [[null, FILE], 1]);
  p.opened.value = { path: "b.png" };
  p.opened.value = { path: "c.png" };
  assert.deepEqual([w.entries, w.at], [[null, FILE], 1], "next and previous push nothing");
});

test("the browser's own Back closes the file, and leaves the page where it was before the file", () => {
  const w = win();
  const p = page(w);
  p.opened.value = { path: "a.png" };
  w.go(-1);
  assert.deepEqual([p.closed, p.opened.value, w.at, w.pending], [["back"], null, 0, []]);
});

test("the file closed by its button steps off its entry: no dead entry, and the Back after it is the page's own", () => {
  const w = win();
  const p = page(w);
  p.opened.value = { path: "a.png" };
  p.opened.value = null;
  assert.deepEqual(w.pending, [-1], "the page steps back itself");
  w.land();
  assert.deepEqual([w.at, p.closed], [0, []], "on the page's own entry; that step closed nothing");
  // a file opened again takes the entry's place (the forward one is replaced)
  p.opened.value = { path: "b.png" };
  assert.deepEqual([w.entries, w.at], [[null, FILE], 1]);
});

test("a file opened again before the page's step back landed: the entry is put right when it lands, and the file stays open", () => {
  const w = win();
  const p = page(w);
  p.opened.value = { path: "a.png" };
  p.opened.value = null;
  p.opened.value = { path: "b.png" };
  w.land();
  assert.deepEqual([w.entries, w.at, p.closed, p.opened.value], [[null, FILE], 1, [], { path: "b.png" }]);
});

test("a reload with a file open: the page starts on the file's entry with no file open and steps off it, so Back works as before the file", () => {
  const w = win([null, FILE], 1);
  const p = page(w);
  assert.deepEqual(w.pending, [-1]);
  w.land();
  assert.deepEqual([w.at, p.closed], [0, []]);
  // a step forward onto the entry, with no file open: off it again
  w.go(1);
  w.land();
  assert.equal(w.at, 0);
  // and a file opened then is closed by one Back
  p.opened.value = { path: "a.png" };
  w.go(-1);
  assert.deepEqual([p.closed, w.at], [["back"], 0]);
});

test("unmounted, it hears no more", () => {
  const w = win();
  const p = page(w);
  p.off();
  p.opened.value = { path: "a.png" };
  assert.deepEqual(w.entries, [null]);
});

test("what a renderer asks to open, and who opens it", () => {
  assert.deepEqual(pathAsk({ path: "plots", dir: true }), { dir: "plots" });
  assert.deepEqual(pathAsk({ path: "a.png" }), { file: "a.png", how: { beside: true, among: [] } });
  assert.deepEqual(pathAsk({ path: "a.png", among: ["a.png", null, "b.png"] }), { file: "a.png", how: { beside: true, among: ["a.png", "b.png"] } });
  // a line goes along when it is one, and only with a file
  assert.deepEqual(pathAsk({ path: "run.py", line: 42 }), { file: "run.py", how: { beside: true, among: [], line: 42 } });
  for (const line of [0, -3, 1.5, "42", null, NaN]) assert.deepEqual(pathAsk({ path: "run.py", line }), { file: "run.py", how: { beside: true, among: [] } }, String(line));
  assert.deepEqual(pathAsk({ path: "plots", dir: true, line: 4 }), { dir: "plots" });
  const got = [];
  const open = hostOpenOf((id) => got.push(`agent ${id}`), (t) => got.push(`path ${t.path}`));
  open("chat");
  open({ path: "a.png" });
  assert.deepEqual(got, ["agent chat", "path a.png"]);
  // a page host that opens no agent still opens a path
  const none = hostOpenOf(undefined, (t) => got.push(`path ${t.path}`));
  none({ path: "b.png" });
  assert.throws(() => none("chat"), /opens no agent/);
  assert.deepEqual(openedBar({ id: "v", path: "a.png", among: ["a.png"], at: 0, beside: true, before: {} }), { path: "a.png", among: ["a.png"], at: 0 });
  assert.deepEqual(openedBar({ id: "v", path: "run.py", among: ["run.py"], at: 0, line: 42, beside: true, before: {} }), { path: "run.py", among: ["run.py"], at: 0, line: 42 });
  assert.equal(openedBar(null), null);
});
