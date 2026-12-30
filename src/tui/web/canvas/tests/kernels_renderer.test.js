import { test } from "node:test";
import assert from "node:assert/strict";
import * as api from "../../../bundles/fantastic-kernels/src/kernels_renderer.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE KERNEL LIST RENDERER (#871): its pure shaping (the agent's `kernels` -> rows).

const plain = (v) => JSON.parse(JSON.stringify(v));

test("the rows: this kernel first and marked, then each connected kernel by short guid", () => {
  const rows = plain(api.kernelRows([{ guid: "99aabbccdd", via: "ws" }, { guid: "abcdef123456", name: "demo", here: true }, { guid: "" }, {}, null]));
  assert.equal(rows.length, 2, "a row with no guid is no kernel");
  assert.deepEqual([rows[0]["here"], rows[0]["name"]], [true, "demo"]);
  assert.deepEqual([rows[1]["here"], rows[1]["name"], rows[1]["guid"], rows[1]["via"]], [false, "99aabb", "99aabbccdd", "ws"]);
  assert.deepEqual(plain(api.kernelRows(undefined)), [], "no list: no rows");
});

// THE DECLARED VIEW, MOUNTED (#871): the module the bundle serves, in a fake DOM — this
// kernel's line, the connected ones under it once it is pressed; read again on `tree_changed`, so a kernel that stopped answering (gone
// from the agent's list) leaves the rail; a click on a connected kernel says `select_kernel`.
class El {
  children = [];
  attrs = {};
  get tagName() {
    return this.tag.toUpperCase();
  }
  insertAdjacentHTML() {}
  dataset = {};
  className = "";
  type = "";
  handlers = {};
  text = "";
  tag;
  constructor(tag) {
    this.tag = tag;
  }
  get textContent() {
    return this.text + this.children.map((c) => c.textContent).join("");
  }
  set textContent(v) {
    this.text = v;
    this.children = [];
  }
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  setAttribute(k, v) {
    this.attrs[k] = v;
  }
  addEventListener(ev, fn) {
    this.handlers[ev] = fn;
  }
}

// the mounted module draws with this page's document
globalThis.document = { createElement: (t) => new El(t) };

function mounted(first, later) {
  const strip = new El("nav");
  const body = new El("div");
  Object.defineProperty(body, "innerHTML", {
    set(html) {
      assert.match(html, /id="strip"/, "the rail is the strip");
      body.children = [strip];
    },
  });
  const root = Object.assign(new El("root"), { getElementById: (id) => (id === "strip" ? strip : null) });
  const posts = [];
  let ear = null;
  let off = 0;
  const reads = [...later];
  const unmount = api.mount({
    id: "kernels",
    root,
    body,
    page: { skin: "", keep: (make) => make() },
    reflect: { kernels: first },
    // each read answers the next list, or the last one again
    agent: { reflect: () => ({ kernels: reads.length > 1 ? reads.shift() : reads[0] }), on: (fn) => ((ear = fn), () => off++) },
    // each post kept as plain data
    bus: { post: (topic, msg) => posts.push([topic, JSON.parse(JSON.stringify(msg))]) },
  });
  const tiles = () => strip.children.map((b) => ({ part: b.dataset["part"], here: b.className.includes("here"), text: b.textContent, label: b.attrs["aria-label"], button: b.tag === "button" }));
  const fire = (ev) => ear(ev);
  return { tiles, strip, posts, fire, unmount, offs: () => off };
}

const settle = () => new Promise((r) => setImmediate(r));
const HERE = { guid: "abcdef123456", name: "demo", here: true };
const PEER = { guid: "99aabbccdd", via: "ws" };

test("the declared view: this kernel alone is one line and no button", async () => {
  const v = mounted([HERE], [[HERE]]);
  await settle();
  assert.deepEqual(v.tiles(), [{ part: "kernel:here", here: true, text: "demothis computer", label: undefined, button: false }]);
  assert.deepEqual(v.strip.children[0].handlers, {}, "nothing to unfold, no kernel to switch to");
});

test("the declared view: the line counts the connected kernels and unfolds them; once one stops answering a tree_changed drops it", async () => {
  const v = mounted([HERE, PEER], [[HERE, PEER], [HERE]]);
  await settle();
  assert.deepEqual(v.tiles().map((t) => [t.part, t.text, t.button]), [["kernel:here", "demothis computer, 1 more", true]]);
  v.strip.children[0].handlers["click"]();
  assert.deepEqual(v.tiles().map((t) => [t.part, t.here]), [["kernel:here", true], ["kernel:99aabbccdd", false]]);
  assert.equal(v.tiles()[1].label, "Kernel 99aabb via ws");
  v.strip.children[1].handlers["click"]();
  assert.deepEqual(v.posts, [["sidebar", { from: "kernels", type: "select_kernel", guid: "99aabbccdd" }]]);
  v.fire({ type: "status" });
  await settle();
  assert.equal(v.tiles().length, 2, "another event reads nothing again");
  v.fire({ type: "tree_changed" });
  await settle();
  assert.deepEqual(v.tiles().map((t) => t.part), ["kernel:here"], "the kernel that went away is gone from the list");
  v.unmount();
  assert.equal(v.offs(), 1, "unmounted: it listens no more");
});

test("the declared view: a read with no list keeps the one it has", async () => {
  const v = mounted([HERE, PEER], []);
  await settle();
  v.strip.children[0].handlers["click"]();
  v.fire({ type: "tree_changed" });
  await settle();
  assert.equal(v.tiles().length, 2);
});

test("unfolded before a remount, unfolded after it", () => {
  const kept = { open: false };
  const of = () => new api.KernelsVM({ agent: fakeAgent(fakeKernel({}), "kernels"), bus: { post() {} }, id: "kernels", kernels: [HERE, PEER], kept });
  of().toggle();
  assert.equal(of().open.value, true);
});

// THE VIEW-MODEL (#1100): `KernelsVM` with no DOM: the list it starts with, read again on
// `tree_changed`, and `select_kernel` said on the bus.
const make = (replies, kernels = [HERE]) => {
  const kernel = fakeKernel({ replies });
  const posts = [];
  const vm = new api.KernelsVM({ agent: fakeAgent(kernel, "kernels"), bus: { post: (t, m) => void posts.push([t, m]) }, id: "kernels", kernels });
  return { kernel, posts, vm };
};

test("the view-model: the list it starts with, then its agent's after the read", async () => {
  const { kernel, vm } = make({ reflect: { kernels: [HERE, PEER] } });
  assert.deepEqual(vm.rows.value.map((r) => r.key), ["here"]);
  await flush();
  assert.deepEqual(kernel.sent("kernels"), [{ type: "reflect" }]);
  assert.deepEqual(vm.rows.value.map((r) => r.key), ["here", "99aabbccdd"]);
});

test("the view-model reads again on tree_changed only; selectKernel says select_kernel", async () => {
  const { kernel, posts, vm } = make({ reflect: { kernels: [HERE] } });
  await flush();
  kernel.emit("kernels", { type: "status" });
  kernel.emit("kernels", { type: "tree_changed" });
  await flush();
  assert.equal(kernel.sent("kernels", "reflect").length, 2);
  vm.selectKernel("99aabbccdd");
  assert.deepEqual(posts, [["sidebar", { from: "kernels", type: "select_kernel", guid: "99aabbccdd" }]]);
});

test("a read that lands after the view went changes nothing; dispose ends the watch", async () => {
  const { kernel, vm } = make({});
  assert.equal(kernel.watching("kernels"), 1);
  vm.dispose();
  assert.equal(kernel.watching("kernels"), 0);
  kernel.resolve("reflect", { kernels: [HERE, PEER] });
  await flush();
  assert.deepEqual(vm.rows.value.map((r) => r.key), ["here"]);
});

test("the page's socket came back: the agent's list is read again", async () => {
  const kernel = fakeKernel({ replies: { reflect: { kernels: [HERE, PEER] } } });
  const page = fakePage();
  const vm = new api.KernelsVM({ agent: fakeAgent(kernel, "kernels"), bus: { post() {} }, id: "kernels", page });
  await flush();
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("kernels", "reflect").length, 2);
  vm.dispose();
  assert.equal(page.listening(), 0);
});
