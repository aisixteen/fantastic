import { test } from "node:test";
import assert from "node:assert/strict";
import { memoryStorage } from "./testkit.js";
import { MIN_WIDTH, REST, SidebarVM, mount, readWidth, widthAt, widthKey, writeWidth } from "../../../bundles/fantastic-sidebar/src/sidebar_renderer.js";

// THE SIDEBAR RENDERER (#871): it mounts each child its `reflect` names as `parts`, in that order,
// one under another, and takes them all down with it; one control hides them all.

class El {
  children = [];
  attrs = {};
  className = "";
  textContent = "";
  style = {
    props: {},
    setProperty(k, v) {
      this.props[k] = v;
    },
    removeProperty(k) {
      delete this.props[k];
    },
  };
  /** what the browser measured it (a test sets it) */
  drawn = 320;
  getBoundingClientRect() {
    return { width: this.drawn };
  }
  setPointerCapture(id) {
    this.captured = id;
  }
  parent = null;
  get parentNode() {
    return this.parent;
  }
  hidden = false;
  /** An element has one place: put elsewhere it leaves the one it had, and loses the focus, as in the browser. */
  appendChild(c) {
    if (c.parent !== null) {
      const root = c.getRootNode();
      if (root.activeElement === c) root.activeElement = null;
      c.parent.children = c.parent.children.filter((x) => x !== c);
    }
    c.parent = this;
    this.children.push(c);
    return c;
  }
  getRootNode() {
    return this.parent === null ? this : this.parent.getRootNode();
  }
  focus() {
    this.getRootNode().activeElement = this;
  }
  setAttribute(k, v) {
    this.attrs[k] = v;
  }
  handlers = {};
  addEventListener(ev, fn) {
    this.handlers[ev] = fn;
  }
}
const under = (el) => el.children.flatMap((c) => [c, ...under(c)]);
const part = (el, name) => under(el).filter((e) => e.attrs["data-part"] === name);
/** The one control, wherever it stands in `body`. */
const control = (body) => {
  const got = part(body, "show-hide");
  assert.equal(got.length, 1, "one control");
  return got[0];
};
/** The sidebar of `parts` drawn in a body of its own: {root, body, col, strip, off}. */
const drawn = (parts, page = {}) => {
  const root = new El();
  const body = new El();
  const off = mount({ id: "sidebar", root, body, reflect: { parts }, page: { keep: (make) => make(), mount: () => () => {}, ...page } });
  const [col, strip] = body.children;
  return { root, body, col, strip, off };
};
// the mounted module draws with this page's document
globalThis.document = { createElement: () => new El() };

test("the children are mounted one under another in the order the sidebar names them, the last with the height left, and unmounted with it", () => {
  const mounted = [];
  const off = [];
  const s = drawn(["kernels", "agents"], { mount: (id, el) => (mounted.push({ id, el }), () => off.push(id)) });
  assert.deepEqual(mounted.map((m) => m.id), ["kernels", "agents"]);
  assert.deepEqual(part(s.col, "slot"), mounted.map((m) => m.el), "each in a slot of its own, in one column");
  assert.deepEqual(mounted.map((m) => [m.el.attrs["data-agent"], m.el.className]), [["kernels", "part"], ["agents", "part last"]]);
  s.off();
  assert.deepEqual(off, ["kernels", "agents"]);
});

test("a reflect with no parts draws an empty column", () => {
  const body = new El();
  const off = mount({ root: new El(), body, reflect: {}, page: { keep: (make) => make(), mount: () => assert.fail("nothing to mount") } });
  assert.deepEqual(part(body, "slot"), []);
  off();
});

test("one control hides the lists and shows them again; hidden, it stands alone in a narrow strip", () => {
  const s = drawn(["kernels", "agents"]);
  const tog = control(s.body);
  const at = () => [s.col.hidden, s.strip.hidden, tog.parent === s.strip, tog.attrs["aria-label"], tog.attrs["title"], tog.attrs["aria-expanded"]];
  assert.deepEqual(at(), [false, true, false, "Hide the lists", "Hide the lists", "true"]);
  tog.handlers["click"]();
  assert.deepEqual(at(), [true, false, true, "Show the lists", "Show the lists", "false"]);
  assert.equal(control(s.body), tog, "the same button, moved");
  assert.equal(part(s.col, "slot").length, 2, "the children stay mounted");
  tog.handlers["click"]();
  assert.deepEqual(at(), [false, true, false, "Hide the lists", "Hide the lists", "true"]);
});

test("the control pressed with the keyboard keeps the focus where it moves, so the same key shows the lists again", () => {
  const s = drawn(["kernels", "agents"]);
  const tog = control(s.body);
  tog.focus();
  tog.handlers["click"]();
  assert.equal(s.body.activeElement, tog);
  tog.handlers["click"]();
  assert.equal(s.body.activeElement, tog);
});

// THE VIEW-MODEL (#1100): `SidebarVM` with no DOM
test("the view-model: the lists show at first; a toggle hides them, another shows them", () => {
  const vm = new SidebarVM();
  assert.equal(vm.hidden.value, false);
  vm.toggle();
  assert.equal(vm.hidden.value, true);
  vm.toggle();
  assert.equal(vm.hidden.value, false);
});

// THE STATE (#1251): whether the person hid the lists is the page's model, kept across a remount.
test("lists hidden before a remount are still hidden after it", () => {
  let kept;
  const page = { keep: (make) => (kept ??= make()) };
  const first = drawn(["kernels", "agents"], page);
  control(first.body).handlers["click"]();
  first.off();
  const again = drawn(["kernels", "agents"], page);
  assert.deepEqual([again.col.hidden, again.strip.hidden], [true, false]);
  assert.deepEqual(kept, { hidden: true });
});

// THE WIDTH (#1364): the column's edge is dragged; the browser keeps the width.
test("a drag stays between the least width and what the page leaves; the default is all a 768px page gives", () => {
  assert.equal(widthAt(400.4, 1400), 400, "whole pixels");
  assert.equal(widthAt(20, 1400), MIN_WIDTH);
  assert.equal(widthAt(5000, 1400), 1400 - REST);
  assert.equal(widthAt(500, 768), 320);
});

test("the width is kept under the sidebar's own key; nonsense, no store or one that refuses is no width", () => {
  const store = memoryStorage();
  assert.equal(readWidth(store, "sidebar"), null, "none was dragged");
  writeWidth(store, "sidebar", 412);
  assert.equal(readWidth(store, "sidebar"), 412);
  assert.equal(readWidth(store, "other"), null);
  for (const bad of ["wide", "-3", "1.5", "", "12"]) {
    store.setItem(widthKey("sidebar"), bad);
    assert.equal(readWidth(store, "sidebar"), null, bad);
  }
  const refuses = { getItem: () => { throw new Error("no"); }, setItem: () => { throw new Error("no"); } };
  assert.equal(readWidth(refuses, "sidebar"), null);
  writeWidth(refuses, "sidebar", 412);
  assert.equal(readWidth(null, "sidebar"), null);
  writeWidth(null, "sidebar", 412);
});

test("the view-model: a drag widens at once and is kept when it ends; the next one starts with it", () => {
  const store = memoryStorage();
  const vm = new SidebarVM({ store, id: "sidebar" });
  assert.equal(vm.width.value, null, "the default");
  vm.widened();
  assert.equal(readWidth(store, "sidebar"), null, "a press with no drag keeps nothing");
  vm.widen(450, 1400);
  assert.equal(vm.width.value, 450);
  assert.equal(readWidth(store, "sidebar"), null, "not while it is dragged");
  vm.widened();
  assert.equal(new SidebarVM({ store, id: "sidebar" }).width.value, 450);
});

test("the edge of the column, dragged, draws the new width and keeps it for the next page", () => {
  globalThis.localStorage = memoryStorage();
  globalThis.innerWidth = 1400;
  const draw = () => drawn(["kernels", "agents"]).col;
  const row = draw();
  const edges = part(row, "side-edge");
  assert.equal(edges.length, 1);
  const [edge] = edges;
  assert.deepEqual(row.style.props, {}, "the default width is the style's");
  edge.handlers["pointermove"]({ clientX: 900 });
  assert.deepEqual(row.style.props, {}, "a pointer that only passes drags nothing");
  edge.handlers["pointerdown"]({ button: 0, pointerId: 7, clientX: 385 });
  assert.equal(edge.captured, 7);
  edge.handlers["pointermove"]({ clientX: 485 });
  assert.equal(row.style.props["--side-w"], "420px");
  edge.handlers["pointerup"]({});
  edge.handlers["pointermove"]({ clientX: 900 });
  assert.equal(row.style.props["--side-w"], "420px", "released: it stays");
  assert.equal(draw().style.props["--side-w"], "420px", "a new page draws it so wide");
  delete globalThis.localStorage;
});
