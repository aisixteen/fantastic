import { test } from "node:test";
import assert from "node:assert/strict";
import { memoryStorage } from "./testkit.js";
import { MIN_WIDTH, REST, SidebarVM, mount, readWidth, widthAt, widthKey, writeWidth } from "../../../bundles/fantastic-sidebar/src/sidebar_renderer.js";

// THE SIDEBAR RENDERER (#871): it mounts each child its `reflect` names as `parts`, in that order,
// each in a part of its own, and takes them all down with it.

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
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  setAttribute(k, v) {
    this.attrs[k] = v;
  }
  handlers = {};
  addEventListener(ev, fn) {
    this.handlers[ev] = fn;
  }
}
const named = (el, cls) => el.children.find((c) => c.className === cls);
// the mounted module draws with this page's document
globalThis.document = { createElement: () => new El() };

test("the parts are mounted in the order the sidebar names them, and unmounted with it", () => {
  const mounted = [];
  const off = [];
  const body = new El();
  const root = new El();
  const unmount = mount({
    root,
    body,
    reflect: { parts: ["kernels", "agents"] },
    page: { skin: "", keep: (make) => make(), mount: (id, el) => (mounted.push({ id, el }), () => off.push(id)) },
  });
  assert.deepEqual(mounted.map((m) => m.id), ["kernels", "agents"]);
  assert.deepEqual(mounted.map((m) => m.el.attrs["data-agent"]), ["kernels", "agents"]);
  const row = body.children[0];
  assert.equal(row.children.length, 2, "one part per child, side by side in one row");
  assert.deepEqual(row.children.map((p) => named(p, "slot")), mounted.map((m) => m.el), "each child draws in the slot of its part");
  unmount();
  assert.deepEqual(off, ["kernels", "agents"]);
});

test("a reflect with no parts draws an empty column", () => {
  const body = new El();
  mount({ root: new El(), body, reflect: {}, page: { keep: (make) => make(), mount: () => assert.fail("nothing to mount") } })();
  assert.equal(body.children[0].children.length, 0);
});

test("each part has its own show/hide control; one part's control leaves the other as it was", () => {
  const body = new El();
  mount({ root: new El(), body, reflect: { parts: ["kernels", "agents"] }, page: { keep: (make) => make(), mount: () => () => {} } });
  const [kernels, agents] = body.children[0].children;
  assert.deepEqual([kernels.attrs["data-open"], agents.attrs["data-open"]], ["true", "true"]);
  assert.equal(named(kernels, "tog").attrs["aria-label"], "Hide kernels");
  named(kernels, "tog").handlers["click"]();
  assert.deepEqual([kernels.attrs["data-open"], agents.attrs["data-open"]], ["false", "true"]);
  assert.equal(named(kernels, "tog").attrs["aria-label"], "Show kernels");
  named(kernels, "tog").handlers["click"]();
  assert.equal(kernels.attrs["data-open"], "true");
});

// THE VIEW-MODEL (#1100): `SidebarVM` with no DOM: every part shows, and each toggles alone.
test("the view-model: every part shows at first; a toggle hides one part and shows it again", () => {
  const vm = new SidebarVM({ parts: ["kernels", "agents"] });
  assert.deepEqual(vm.shown.value, [{ id: "kernels", open: true }, { id: "agents", open: true }]);
  vm.toggle("agents");
  assert.deepEqual(vm.shown.value, [{ id: "kernels", open: true }, { id: "agents", open: false }]);
  vm.toggle("agents");
  assert.deepEqual(vm.hidden.value, {});
  assert.deepEqual(new SidebarVM({}).shown.value, [], "no parts named: none");
});

// THE STATE (#1251): the parts the person hid are the page's model, kept across a remount.
test("a part hidden before a remount is still hidden after it", () => {
  let kept;
  const page = { keep: (make) => (kept ??= make()), mount: () => () => {} };
  const first = new El();
  const off = mount({ root: new El(), body: first, reflect: { parts: ["kernels", "agents"] }, page });
  named(first.children[0].children[0], "tog").handlers["click"]();
  off();
  const again = new El();
  mount({ root: new El(), body: again, reflect: { parts: ["kernels", "agents"] }, page });
  const [kernels, agents] = again.children[0].children;
  assert.deepEqual([kernels.attrs["data-open"], agents.attrs["data-open"]], ["false", "true"]);
  assert.deepEqual(kept, { hidden: { kernels: true } });
});

// THE WIDTH (#1364): the last part's edge is dragged; the browser keeps the width.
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
  const vm = new SidebarVM({ parts: ["kernels", "agents"], store, id: "sidebar" });
  assert.equal(vm.width.value, null, "the default");
  vm.widened();
  assert.equal(readWidth(store, "sidebar"), null, "a press with no drag keeps nothing");
  vm.widen(450, 1400);
  assert.equal(vm.width.value, 450);
  assert.equal(readWidth(store, "sidebar"), null, "not while it is dragged");
  vm.widened();
  assert.equal(new SidebarVM({ store, id: "sidebar" }).width.value, 450);
});

test("the edge of the last part, dragged, draws the new width and keeps it for the next page", () => {
  globalThis.localStorage = memoryStorage();
  globalThis.innerWidth = 1400;
  const draw = () => {
    const body = new El();
    mount({ id: "sidebar", root: new El(), body, reflect: { parts: ["kernels", "agents"] }, page: { keep: (make) => make(), mount: () => () => {} } });
    return body.children[0];
  };
  const row = draw();
  const [kernels, agents] = row.children;
  assert.equal(named(kernels, "edge"), undefined, "only the column's own edge");
  const edge = named(agents, "edge");
  assert.equal(edge.attrs["data-part"], "side-edge");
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
