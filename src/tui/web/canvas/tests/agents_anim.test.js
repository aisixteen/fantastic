import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { view } from "@fantastic/client/vm.js";
import { FACE_CSS, badgeOf, ringAt, ringCss, sublineOf } from "@fantastic/client/face.js";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";
import { fakeClock } from "./testkit.js";

// #989: a repaint of the agent list must not restart a running animation. A status_changed that
// repeats the agent's phase draws nothing; a row another one's change is not about stays the element it is
// (#1522); a row made anew takes its spin from one shared clock (a negative animation-delay), so it carries
// on where it was.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8");

// a fake element that keeps its children in their places and records every style.setProperty
class El {
  id = "";
  className = "";
  hidden = false;
  value = "";
  innerHTML = "";
  dataset = {};
  children = [];
  parentNode = null;
  scrollTop = 0;
  props = [];
  style = { setProperty: (k, v) => { this.props.push([k, v]); } };
  set textContent(v) { if (v === "") this.children = []; }
  get textContent() { return ""; }
  insertBefore(c, at) { this.children.splice(at === null ? this.children.length : this.children.indexOf(at), 0, c); c.parentNode = this; return c; }
  appendChild(c) { return this.insertBefore(c, null); }
  remove() { this.parentNode.children = this.parentNode.children.filter((c) => c !== this); }
  setAttribute() {}
  addEventListener() {}
  getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0 }; }
}

globalThis.document = { createElement: () => new El() };

const node = (id) => ({ id, children: [] });
const TREE = { id: "root", children: [{ id: "chat_a", children: [node("notes")] }, node("chat_b")] };

// draws the view-model of a tree of two chats (chat_a thinking, chat_b at rest) and a tool, its
// clock (the one the animations read) at `now`; resolves once its first rows are drawn
async function mounted(now = 0) {
  const els = {};
  const get = (id) => (els[id] ??= Object.assign(new El(), { id, parentNode: new El() }));
  let hear = () => assert.fail("the view heard nothing");
  const now_ = { tree: TREE };
  const replies = { get tree() { return { tree: now_.tree }; }, chats: { tree: ["chat_a", "chat_b"] }, inquiries: { inquiries: [] } };
  const clock = fakeClock(now);
  const vm = new api.AgentsVM({
    id: "agents_1",
    page: { skin: "" },
    agent: {
      call: (p) => Promise.resolve(replies[p.type] ?? null),
      reflect: () => Promise.resolve({ phases: { chat_a: "thinking" } }),
      on: (f) => { hear = f; return () => {}; },
    },
    bus: { post() {}, on: () => () => {} },
    clock,
  });
  const off = view({ getElementById: get }, vm, api.render);
  const unmount = () => { off(); vm.dispose(); };
  const tree = get("tree");
  for (let i = 0; i < 1000 && tree.children.length < 3; i++) await new Promise((r) => setImmediate(r));
  assert.equal(tree.children.length, 3, "the first rows are drawn");
  return { tree, hear: (ev) => hear(ev), unmount, clock, vm, now: now_ };
}

// the tile (`.gl`) of an agent's row
function glyphOf(tree, id) {
  const row = tree.children.find((r) => r.dataset.id === id);
  assert.ok(row, "a row for " + id);
  const find = (e) => e.className.split(" ").includes("gl") ? e : e.children.map(find).find((x) => x !== undefined);
  const g = find(row);
  assert.ok(g, "a tile in the row of " + id);
  return g;
}

test("sameStatus: the agent's current phase again is the same; idle is the same as no phase", () => {
  assert.equal(api.sameStatus({ a: "working" }, "a", "working"), true);
  assert.equal(api.sameStatus({ a: "working" }, "a", "paused"), false);
  assert.equal(api.sameStatus({ a: "working" }, "b", "working"), false);
  assert.equal(api.sameStatus({}, "a", "idle"), true);
  assert.equal(api.sameStatus({ a: "working" }, "a", "idle"), false);
});

test("a status_changed with the phase the agent already has repaints nothing", async () => {
  const { tree, hear, unmount } = await mounted();
  const ev = (agent, phase) => ({ type: "status_changed", agent, phase });
  let rows = tree.children;
  /** the rows made anew since the last look */
  const anew = () => {
    const out = tree.children.filter((r) => !rows.includes(r)).map((r) => r.dataset.id);
    rows = [...tree.children];
    return out;
  };
  rows = [...rows];
  hear(ev("chat_a", "thinking"));
  hear(ev("chat_a", "thinking"));
  assert.deepEqual(anew(), [], "the phase chat_a already has repaints nothing");
  hear(ev("chat_a", "paused"));
  assert.deepEqual(anew(), ["chat_a"], "another phase repaints its row");
  hear(ev("chat_a", "paused"));
  assert.deepEqual(anew(), [], "the same phase again repaints nothing");
  hear(ev("chat_b", "idle"));
  assert.deepEqual(anew(), [], "idle for an agent at rest repaints nothing");
  hear(ev("chat_b", "thinking"));
  assert.deepEqual(anew(), ["chat_b"], "a first phase repaints");
  unmount();
});

test("the border that runs: a negative delay from the shared clock, the same for every picture drawn at that moment", () => {
  assert.equal(ringAt(1600 * 3 + 400), "-400ms");
  // one clock: a picture drawn a moment later is that much further on
  assert.equal(ringAt(1600 * 3 + 650), "-650ms");
});

test("a row made anew keeps its animation: --sd from the shared clock, on a working chat's tile only; one that stays is not touched", async () => {
  const { tree, hear, unmount, clock } = await mounted(123456);
  const want = (now) => [["--sd", ringAt(now)]];
  assert.deepEqual(glyphOf(tree, "chat_a").props, want(123456), "the working chat's tile");
  assert.deepEqual(glyphOf(tree, "chat_b").props, [], "a chat at rest has no delay");
  assert.deepEqual(glyphOf(tree, "notes").props, [], "a tool has no delay");
  // another chat's line: the working chat's tile is the same one, and spins on
  clock.tick(5000);
  const tile = glyphOf(tree, "chat_a"), other = glyphOf(tree, "chat_b");
  hear({ type: "line_summary_changed", agent: "chat_b", text: "hello", ts: 123456 / 1000 });
  assert.notEqual(glyphOf(tree, "chat_b"), other, "the line is drawn");
  assert.equal(glyphOf(tree, "chat_a"), tile);
  assert.deepEqual(tile.props, want(123456));
  // its own line: its new tile is further on, by the clock
  hear({ type: "line_summary_changed", agent: "chat_a", text: "hello", ts: 123456 / 1000 });
  assert.deepEqual(glyphOf(tree, "chat_a").props, want(123456 + 5000), "the new tile takes the clock's position");
  assert.deepEqual(glyphOf(tree, "chat_b").props, [], "still none at rest");
  unmount();
});

// AT WORK THE BORDER OF THE PICTURE RUNS (#1523): in the list, in a cell's head and in the chat's own head
test("at work: a line around the picture with no size of its own, a light that only turns in it, by the page's clock; still for less motion", () => {
  const css = ringCss(".x").replace(/\s+/g, " ");
  const [, line] = /\.x \{([^}]*)\}/.exec(css), [, light] = /\.x::before \{([^}]*)\}/.exec(css);
  assert.match(line, /inset: calc\(-1 \* var\(--off\)\);.*width: auto; height: auto;.*overflow: hidden; pointer-events: none;.*border-radius: calc\(var\(--corner, var\(--fc-radius-card\)\) \+ var\(--off\)\).*mask: .*content-box exclude/);
  assert.match(light, /animation: ring-round 1600ms linear infinite; animation-delay: var\(--sd, 0ms\)/);
  assert.match(css, /@keyframes ring-round \{ to \{ transform: rotate\(1turn\); \} \}/, "nothing but a transform moves");
  assert.match(css, /prefers-reduced-motion: reduce\) \{ \.x \{ background: [^}]*\} \.x::before \{ display: none; \} \}/);
  const chat = readFileSync(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js", import.meta.url), "utf8");
  assert.ok(src.includes('ringCss(".badge.active")') && chat.includes('ringCss(".badge[data-state=working]")') && FACE_CSS.includes(".bdg.working::before"));
});

test("a chat that is done has no sign on its picture, in the list and in a cell's head; its word stays", async () => {
  const { tree, hear, unmount } = await mounted(1000);
  hear({ type: "status_changed", agent: "chat_a", phase: "thinking" });
  assert.deepEqual(glyphOf(tree, "chat_a").children.slice(1).map((b) => b.className), ["badge active"]);
  hear({ type: "status_changed", agent: "chat_a", phase: "done" });
  assert.equal(glyphOf(tree, "chat_a").children.length, 1, "the picture alone");
  hear({ type: "status_changed", agent: "chat_a", phase: "failed" });
  assert.deepEqual(glyphOf(tree, "chat_a").children.slice(1).map((b) => b.className), ["badge failed"]);
  unmount();
  assert.deepEqual(badgeOf("done"), { cls: "", sign: "" });
  assert.deepEqual(badgeOf("working"), { cls: "bdg working", sign: "" });
  assert.equal(sublineOf("ai_chat.tools", { state: "done", label: "" }), "Done");
  assert.deepEqual([api.stateOf("done", false).label, api.stateOf("done", false).glyph], ["done", ""]);
});

// WHAT MOVES IN A REDRAWN LIST: a row that changed is made anew; only what differs from the last drawing moves
const settled = () => new Promise((r) => setImmediate(() => setImmediate(r)));
/** the rows that move, `id: classes` */
const moving = (tree) => tree.children.map((r) => [r.dataset.id, r.className.split(" ").filter((c) => c.startsWith("m-")).join(" ")]).filter(([, c]) => c !== "").map(([id, c]) => `${id}: ${c}`);

test("the first rows are just there; a rebuild moves none of them; a row that came does, and goes on through the next rebuild", async () => {
  const { tree, hear, unmount, clock, now } = await mounted(1000);
  await settled();
  assert.deepEqual(moving(tree), [], "the first drawing");
  const line = (text) => hear({ type: "line_summary_changed", agent: "chat_b", text, ts: 1 });
  line("hello");
  assert.deepEqual(moving(tree), [], "a rebuild with the same rows");
  now.tree = { id: "root", children: [TREE.children[0], { id: "chat_b", children: [node("made")] }] };
  hear({ type: "tree_changed" });
  await settled();
  assert.deepEqual(moving(tree), ["made: m-in"]);
  clock.tick(50);
  line("hello again");
  assert.deepEqual(moving(tree), ["made: m-in"], "still coming in");
  assert.deepEqual(tree.children.find((r) => r.dataset.id === "made").props, [["--m-in", "-0ms"]], "the same row: its motion was not begun again");
  clock.tick(500);
  line("and again");
  assert.deepEqual(moving(tree), [], "it has come");
  unmount();
});

test("a sign pops when its state changes, and only that one; a chat at work has its border, a done one nothing", async () => {
  const { tree, hear, unmount, clock } = await mounted(1000);
  await settled();
  const phase = (agent, p) => hear({ type: "status_changed", agent, phase: p });
  phase("chat_b", "thinking");
  assert.deepEqual(moving(tree), [], "it works: its border runs");
  phase("chat_a", "done");
  assert.deepEqual(moving(tree), [], "done has no sign");
  phase("chat_a", "failed");
  assert.deepEqual(moving(tree), ["chat_a: m-pop"]);
  clock.tick(1000);
  phase("chat_b", "failed");
  assert.deepEqual(moving(tree), ["chat_b: m-pop"], "the one that failed before does not pop again");
  unmount();
});

test("a branch opened turns its twisty and brings its rows in; what a filter leaves is just there", async () => {
  const { tree, vm, unmount, clock } = await mounted(1000);
  await settled();
  vm.fold("chat_a");
  assert.deepEqual(moving(tree), ["chat_a: m-shut"]);
  clock.tick(1000);
  vm.fold("chat_a");
  assert.deepEqual(moving(tree), ["chat_a: m-turn", "notes: m-in"]);
  clock.tick(1000);
  vm.setFilter("chat_b");
  vm.setFilter("");
  assert.equal(tree.children.length, 3);
  assert.deepEqual(moving(tree), []);
  unmount();
});

// A click goes to no row when the one it went down on was made anew before it came up
test("while the pointer is down on the list its rows stay; what changed is drawn after the click", async (t) => {
  const { tree, hear, unmount, vm } = await mounted();
  t.after(unmount);
  const on = {}, body = { addEventListener: (k, f) => { on[k] = f; }, removeEventListener: (k) => { delete on[k]; } };
  const late = [], ends = {};
  const win = { addEventListener: (k, f) => { ends[k] = f; }, removeEventListener: (k) => { delete ends[k]; }, setTimeout: (f) => late.push(f) };
  const free = api.holdPressed(body, vm, win);
  const rows = [...tree.children];
  const same = () => tree.children.length === rows.length && tree.children.every((r, i) => r === rows[i]);
  on.pointerdown({ button: 0 });
  hear({ type: "status_changed", agent: "chat_b", phase: "thinking" });
  assert.ok(same(), "the pressed row is the one the release finds");
  ends.pointerup({});
  assert.ok(same(), "the click that comes with the release finds it too");
  late.splice(0).forEach((f) => f());
  assert.ok(!same(), "then the change is drawn");
  assert.ok(glyphOf(tree, "chat_b").className.includes("active"));
  // the press takes the focus from the control that had it (a chat's input): that is no end of the press
  on.pointerdown({ button: 0 });
  ends.blur({ type: "blur", target: {} });
  late.splice(0).forEach((f) => f());
  assert.equal(vm.held.peek(), true, "a control's lost focus lets nothing go");
  ends.blur({ type: "blur", target: win });
  late.splice(0).forEach((f) => f());
  assert.equal(vm.held.peek(), false, "the window's does");
  // another button holds nothing; a press taken away by a scroll or a drag lets go
  on.pointerdown({ button: 2 });
  assert.equal(vm.held.peek(), false);
  on.pointerdown({ button: 0 });
  ends.pointercancel({});
  late.splice(0).forEach((f) => f());
  assert.equal(vm.held.peek(), false);
  free();
  assert.deepEqual([Object.keys(on), Object.keys(ends)], [[], []]);
});
