import { test } from "node:test";
import assert from "node:assert/strict";

// THE DOCK'S VIEW (#1099), in a fake DOM: the boxes of a tree, a tab click, a layout that changes
// its tab or its sizes (the leaves stay mounted: a stream stays live), one that changes its shape.

class Cls {
  constructor() {
    this.s = new Set();
  }
  toggle(c, on) {
    if (on === undefined ? !this.s.has(c) : on) this.s.add(c);
    else this.s.delete(c);
  }
  add(c) {
    this.s.add(c);
  }
  remove(c) {
    this.s.delete(c);
  }
  contains(c) {
    return this.s.has(c);
  }
}
class El {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.parent = null;
    this.dataset = {};
    this.attrs = {};
    this.style = { setProperty(k, v) { this[k] = v; } };
    this.handlers = {};
    this.classList = new Cls();
    this.text = "";
  }
  set className(v) {
    this.classList = new Cls();
    for (const c of v.split(" ").filter(Boolean)) this.classList.add(c);
  }
  set textContent(v) {
    this.text = v;
  }
  get textContent() {
    return this.text;
  }
  append(...cs) {
    cs.forEach((c) => this.appendChild(c));
  }
  appendChild(c) {
    c.remove();
    c.parent = this;
    this.children.push(c);
    return c;
  }
  replaceChildren(...cs) {
    this.children.forEach((c) => (c.parent = null));
    this.children = [];
    this.append(...cs);
  }
  remove() {
    if (this.parent !== null) this.parent.children = this.parent.children.filter((c) => c !== this);
    this.parent = null;
  }
  setAttribute(k, v) {
    this.attrs[k] = v;
  }
  toggleAttribute(k, on) {
    if (on) this.attrs[k] = "";
    else delete this.attrs[k];
  }
  addEventListener(ev, fn) {
    this.handlers[ev] = fn;
  }
  getBoundingClientRect() {
    return { left: 0, top: 0, right: 400, bottom: 300, width: 400, height: 300 };
  }
  setPointerCapture() {}
  find(pred, out = []) {
    if (pred(this)) out.push(this);
    this.children.forEach((c) => c.find(pred, out));
    return out;
  }
}
globalThis.document = { createElement: (t) => new El(t) };
globalThis.window = { addEventListener() {}, removeEventListener() {} };

const { mountDock } = await import("../src/bundles/canvas/dock_view.js");
const { addHere } = await import("../src/bundles/canvas/add_here.js");
const leaf = (id) => ({ kind: "leaf", id });

function world(tree) {
  const log = [];
  const ears = new Set();
  const state = { tree, edits: [], mounts: [], offs: [], drops: [], heads: [], said: "Asks you" };
  const backend = {
    layout: () => state.tree,
    onLayout: (f) => (ears.add(f), () => ears.delete(f)),
    edit: (t) => state.edits.push(t),
    leaf: (id) => (state.mounts.push(id), () => state.offs.push(id)),
    title: (id) => `T-${id}`,
    head: (id, draw) => (draw({ name: `N-${id}`, sub: state.said, state: "asks", handler: "ai_chat.tools" }), (state.draw ??= {})[id] = draw, () => state.heads.push(id)),
    drop: (d) => state.drops.push(d),
    out: (d) => state.drops.push({ out: d }),
  };
  const dnd = { register: (id) => (log.push(`reg ${id}`), () => log.push(`unreg ${id}`)), hit: () => null, over: () => null, end: () => {} };
  const host = new El("div");
  const root = new El("root");
  const off = mountDock({ host, root, backend, dnd, id: "g1" });
  return { host, root, state, dnd, log, off, set: (t) => ears.forEach((f) => f(t)) };
}

const tabsOf = (ids, active) => ({ kind: "tabs", active, items: ids.map(leaf) });
const part = (el, name) => el.find((e) => e.dataset.part === name);

test("tabs: a strip of one tab per item, the active one selected and its page on; a leaf in tabs has no head of its own", () => {
  const w = world(tabsOf(["a", "b"], 1));
  const dock = part(w.host, "dock")[0];
  assert.equal(dock.dataset.agent, "g1");
  const tabs = part(w.host, "tab:a").concat(part(w.host, "tab:b"));
  assert.deepEqual(tabs.map((t) => [t.dataset.agent, t.text, t.attrs["aria-selected"]]), [["a", "T-a", "false"], ["b", "T-b", "true"]]);
  assert.equal(part(w.host, "leaf").length, 2);
  assert.ok(part(w.host, "leaf").every((l) => l.classList.contains("in-tabs")));
  assert.deepEqual(w.state.mounts, ["a", "b"], "both are mounted, the one shown or not");
  const pages = w.host.find((e) => e.classList.contains("dock-page"));
  assert.deepEqual(pages.map((p) => p.classList.contains("on")), [false, true]);
});

test("a tab click shows it and is the page's own edit; nothing is mounted again", () => {
  const w = world(tabsOf(["a", "b"], 0));
  part(w.host, "tab:b")[0].handlers["click"]();
  assert.deepEqual(w.state.edits, [tabsOf(["a", "b"], 1)]);
  assert.deepEqual(w.state.mounts, ["a", "b"], "the stream stays live: no leaf was made again");
  assert.deepEqual(w.state.offs, []);
  assert.equal(part(w.host, "tab:b")[0].attrs["aria-selected"], "true");
});

test("a layout of the same shape (another tab, other sizes) patches in place; a new shape builds the boxes again but keeps the leaves it still has", () => {
  const w = world({ kind: "split", dir: "row", sizes: [0.5, 0.5], items: [leaf("a"), tabsOf(["b", "c"], 0)] });
  const lA = part(w.host, "leaf").find((l) => l.dataset.agent === "a");
  w.set({ kind: "split", dir: "row", sizes: [0.7, 0.3], items: [leaf("a"), tabsOf(["b", "c"], 1)] });
  assert.deepEqual(w.state.mounts, ["a", "b", "c"], "no leaf was made again");
  assert.equal(part(w.host, "leaf").find((l) => l.dataset.agent === "a"), lA, "the same element");
  const grow = w.host.find((e) => e.classList.contains("dock-part")).map((p) => p.style.flexGrow);
  assert.deepEqual(grow, ["0.7", "0.3"]);
  // c is taken out, d comes in on the left: a new shape
  w.set({ kind: "split", dir: "col", sizes: [0.5, 0.5], items: [leaf("d"), leaf("a")] });
  assert.deepEqual(w.state.mounts, ["a", "b", "c", "d"]);
  assert.deepEqual(w.state.offs.sort(), ["b", "c"], "a leaf that left is unmounted");
  assert.ok(w.log.includes("unreg b") && w.log.includes("reg d"));
  assert.equal(part(w.host, "leaf").find((l) => l.dataset.agent === "a"), lA, "a stays, though the boxes changed");
  assert.equal(part(w.host, "leaf-head").length, 2, "in a split each leaf has a head");
});

test("a leaf moved to another box keeps the scroll place of all in it, in its view's shadow root too (#1470)", () => {
  const w = world(leaf("a"));
  const body = part(w.host, "leaf-body")[0];
  const [chat, code] = [new El("div"), new El("pre")];
  // the browser's own: an element taken out of the page stands at its top when it is back
  const out = El.prototype.remove;
  El.prototype.remove = function () {
    if (this.parent !== null) this.find(() => true).forEach((e) => ((e.scrollTop = 0), (e.scrollLeft = 0)));
    if (this.parent !== null && this.find((e) => e === body).length > 0) [chat.scrollTop, code.scrollLeft] = [0, 0];
    out.call(this);
  };
  try {
    body.shadowRoot = { children: [chat] };
    chat.appendChild(code);
    [chat.scrollTop, code.scrollLeft] = [1591, 12];
    w.set({ kind: "split", dir: "row", sizes: [0.5, 0.5], items: [leaf("a"), leaf("b")] });
    assert.deepEqual([chat.scrollTop, code.scrollLeft], [1591, 12], "a cell came");
    w.set(leaf("a"));
    assert.deepEqual([chat.scrollTop, code.scrollLeft], [1591, 12], "and went");
  } finally {
    El.prototype.remove = out;
  }
});

test("a leaf's head says its agent's name and what its view says of it, so the view draws no head of its own; in tabs it does (#1366)", () => {
  const w = world({ kind: "split", dir: "row", sizes: [0.5, 0.5], items: [leaf("a"), tabsOf(["b", "c"], 0)] });
  const at = (name, id) => part(w.host, "leaf").find((l) => l.dataset.agent === id).find((e) => e.dataset.part === name)[0];
  assert.deepEqual([at("leaf-title", "a").text, at("leaf-line", "a").text, at("leaf-line", "a").classList.contains("asks")], ["N-a", "Asks you", true]);
  assert.deepEqual(["a", "b"].map((id) => "data-host-head" in at("leaf-body", id).attrs), [true, false]);
  w.state.draw.a({ name: "N2", sub: "Done", state: "done", handler: "ai_chat.tools" });
  assert.deepEqual([at("leaf-title", "a").text, at("leaf-line", "a").text], ["N2", "Done"]);
  w.off();
  assert.deepEqual(w.state.heads.sort(), ["a", "b", "c"], "a leaf taken down is told nothing more");
});

test("a page that says how to add has one button after the columns: two presses, or one by the keyboard (#1366)", () => {
  const added = [];
  const host = new El("div");
  addHere(host, true, () => {});
  assert.deepEqual(part(host, "add-here"), [], "nor on a page with lists");
  addHere(host, false, (x, y) => added.push([x, y]));
  const b = part(host, "add-here")[0];
  for (const detail of [1, 2, 0]) b.handlers["click"]({ detail, clientX: detail, clientY: 9 });
  assert.deepEqual(added, [[2, 9], [0, 9]]);
  assert.deepEqual(part(world(null).host, "add-here"), [], "no such button in a group");
});

test("a split draws a handle between its parts; no layout draws nothing; unmount takes every leaf down", () => {
  const w = world({ kind: "split", dir: "row", sizes: [0.5, 0.5], items: [leaf("a"), leaf("b")] });
  assert.equal(part(w.host, "dock-handle").length, 1);
  w.set(null);
  assert.equal(part(w.host, "leaf").length, 0);
  assert.deepEqual(w.state.offs.sort(), ["a", "b"]);
  w.off();
  assert.equal(part(w.host, "dock").length, 0);
});

// both members deleted right after each other: the canvas's page writes the group's layout twice, first with
// one name, then with the other (`track`), and the group goes on that; each write comes back as its event
test("a group whose cells are all deleted mounts none of them again while it goes", async () => {
  const { createDocking } = await import("../src/bundles/canvas/dock_page.js");
  let cells = new Map(["a", "b", "g1"].map((id) => [id, { id, handler_module: "h" }]));
  const nothing = () => {};
  const page = createDocking({
    ws: { watch: () => nothing, reflect: async () => ({}), call: async () => ({}) },
    canvas: "c", store: null, el: new El("main"), cells: () => cells, ask: async () => ({}), toast: nothing,
    embed: () => nothing, said: () => undefined, lists: true, land: nothing, redraw: nothing, tell: nothing, group: async () => null,
  });
  const mounts = [];
  let said = nothing;
  const off = page.service({
    id: "g1", root: new El("root"), body: new El("div"), reflect: { layout: tabsOf(["a", "b"], 0) },
    agent: { on: (f) => ((said = f), nothing), call: async () => ({}) },
    page: { mount: (id) => (mounts.push(id), nothing), onReconnect: () => nothing },
  });
  assert.deepEqual(mounts, ["a", "b"]);
  cells = new Map([["g1", { id: "g1", handler_module: "h" }]]);
  said({ type: "layout", layout: leaf("b") });
  said({ type: "layout", layout: leaf("a") });
  assert.deepEqual(mounts, ["a", "b"], "no deleted agent is asked for its view");
  // a member still there is drawn as before
  cells = new Map(["a", "d", "g1"].map((id) => [id, { id, handler_module: "h" }]));
  said({ type: "layout", layout: tabsOf(["a", "d"], 0) });
  assert.deepEqual(mounts, ["a", "b", "d"]);
  off();
});
