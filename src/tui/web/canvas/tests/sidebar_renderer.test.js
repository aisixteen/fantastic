import { test } from "node:test";
import assert from "node:assert/strict";
import { SidebarVM, mount } from "../../../bundles/fantastic-sidebar/src/sidebar_renderer.js";

// THE SIDEBAR RENDERER (#871): it mounts each child its `reflect` names as `parts`, in that order,
// each in a part of its own, and takes them all down with it.

class El {
  children = [];
  attrs = {};
  className = "";
  textContent = "";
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
