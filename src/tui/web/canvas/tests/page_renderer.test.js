import { test } from "node:test";
import assert from "node:assert/strict";
import { PageVM, addressOf, canvasesOf, changes, linkOf, mount, servedOf } from "../../../bundles/fantastic-canvas-page/src/page_renderer.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE CANVAS PAGE'S OWN VIEW (#1467): its address, the canvases it opens, the files it serves.

const LOC = { origin: "http://host:81" };
const AT = "http://host:81/canvas_page/file/index.html";
const MAIN = { id: "canvas_root", main: true, name: "root" };
const GARAGE = { id: "canvas_garage", main: false, name: "garage" };

/** A canvas page agent, child of `web`, whose replies the test changes in place. */
function make() {
  const now = { reflect: { files: ["index.html", "client/boot.js", "client/vm.js", "vendor/a.js"] }, canvases: { canvases: [MAIN, GARAGE] } };
  const kernel = fakeKernel({ replies: { reflect: () => now.reflect, canvases: () => now.canvases } });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn), canvases: () => kernel.call("canvas_root", { type: "canvases" }) };
  const ctx = { id: "canvas_page", agent: fakeAgent(kernel, "canvas_page"), page, reflect: { parent_id: "web" } };
  return { now, kernel, page, ctx };
}
async function started() {
  const m = make();
  const vm = new PageVM(m.ctx, LOC);
  void vm.start();
  await flush();
  return { ...m, vm };
}
const ids = (vm) => vm.canvases.value.list.map((c) => c.id);

test("the address is on the page's own server, and a canvas is named after it", () => {
  assert.equal(addressOf(LOC, "canvas_page"), AT);
  assert.equal(linkOf(AT, "canvas_a&b"), `${AT}?canvas=canvas_a%26b`);
});

test("the served files by their folder at the top", () => {
  assert.deepEqual(servedOf(["b.js", "z/1", "a/b/c", "a/d", "a.js"]), { count: 5, top: ["a.js", "b.js"], folders: [{ folder: "a", count: 2 }, { folder: "z", count: 1 }] });
  assert.deepEqual(servedOf(undefined), { count: 0, top: [], folders: [] });
});

test("the canvases of a reply; a refusal says why", () => {
  assert.deepEqual(canvasesOf({ canvases: [MAIN, { id: "canvas_x" }, {}] }), { why: "", list: [MAIN, { id: "canvas_x", name: "canvas_x", main: false }] });
  assert.deepEqual(canvasesOf({ error: "no", hint: "ask" }), { why: "no — ask", list: [] });
});

test("a canvas made, a listed one gone or changed is another list; any other cell is not", () => {
  const of = (ev) => changes(ev, ["canvas_a"]);
  assert.equal(of({ type: "agent_created", id: "canvas_b", agent: { handler_module: "canvas.tools" } }), true);
  assert.equal(of({ type: "agent_created", id: "chat", agent: { handler_module: "ai_chat.tools" } }), false);
  assert.equal(of({ type: "agent_deleted", id: "canvas_a" }), true);
  assert.equal(of({ type: "agent_updated", id: "canvas_a" }), true);
  assert.equal(of({ type: "agent_updated", id: "chat" }), false);
  assert.equal(of({ type: "canvases" }), false, "a copy of the call the view makes");
});

test("each canvas is followed: one made, renamed or deleted under any of them shows", async () => {
  const { now, kernel, page, vm } = await started();
  assert.deepEqual(ids(vm), ["canvas_root", "canvas_garage"]);
  assert.equal(kernel.sent("canvas_root", "canvases").length, 2, "read, and once more when they are followed");
  const made = { id: "canvas_new", main: false, name: "new" };
  now.canvases = { canvases: [MAIN, GARAGE, made] };
  kernel.emit("canvas_garage", { type: "agent_created", id: "canvas_new", agent: { handler_module: "canvas.tools" } });
  await flush();
  assert.deepEqual(ids(vm), ["canvas_root", "canvas_garage", "canvas_new"]);
  assert.equal(kernel.watching("canvas_new"), 1);
  now.canvases = { canvases: [MAIN, { ...GARAGE, name: "Workshop" }] };
  kernel.emit("canvas_garage", { type: "agent_deleted", id: "canvas_new" });
  await flush();
  assert.deepEqual(vm.canvases.value.list.map((c) => c.name), ["root", "Workshop"]);
  assert.equal(kernel.watching("canvas_new"), 0);
  const asked = kernel.sent("canvas_root", "canvases").length;
  kernel.emit("canvas_root", { type: "agent_updated", id: "chat" });
  await flush();
  assert.equal(kernel.sent("canvas_root", "canvases").length, asked, "another cell reads nothing");
  vm.dispose();
  assert.equal(kernel.watching("canvas_root") + kernel.watching("canvas_garage") + kernel.watching("web") + page.listening(), 0);
});

test("the page's socket came back: the files and the canvases are read again", async () => {
  const { now, page, vm } = await started();
  now.reflect = { files: ["index.html"] };
  now.canvases = { canvases: [MAIN] };
  page.reconnect();
  await flush();
  assert.equal(vm.shown.value.served.count, 1);
  assert.deepEqual(ids(vm), ["canvas_root"]);
});

const open = async (change = () => {}) => {
  const m = make();
  change(m.now);
  const d = drawn((ctx) => mount(ctx, LOC), m.ctx);
  await flush();
  return { ...m, ...d };
};

test("the view: the address, a link for each canvas, the files by folder", () =>
  withDom(async () => {
    const { body, now, kernel, unmount } = await open();
    const p = () => body.parts;
    assert.equal(p()["fact:address"].textContent, AT);
    const link = p()["canvas:canvas_garage"];
    assert.equal(link.nodeName, "A");
    assert.equal(link.getAttribute("href"), `${AT}?canvas=canvas_garage`);
    assert.equal(link.getAttribute("target"), "_blank");
    assert.equal(link.parts["canvas-main"], undefined);
    assert.equal(p()["canvas:canvas_root"].parts["canvas-main"].textContent, "main");
    assert.equal(p()["section:canvases"].parts["section-count"].textContent, "2");
    assert.equal(p()["section:files"].parts["section-count"].textContent, "4");
    assert.equal(p()["fact:top"].textContent, "index.html");
    assert.equal(p()["fact:folder:client"].textContent, "2 files");
    assert.equal(p()["fact:folder:vendor"].textContent, "1 file");
    now.canvases = { canvases: [MAIN, { ...GARAGE, name: "Workshop" }] };
    kernel.emit("canvas_root", { type: "agent_updated", id: "canvas_garage" });
    await flush();
    assert.equal(p()["canvas:canvas_garage"], link, "the link stays the element it was");
    assert.equal(link.parts["canvas-name"].textContent, "Workshop");
    unmount();
    assert.equal(body.childNodes.length, 0);
  }));

test("no canvas, no file, and a refusal of either read each say so", () =>
  withDom(async () => {
    const says = async (change) => {
      const { body } = await open(change);
      return [body.parts["view-empty"], body.parts["view-refused"]].map((e) => e?.textContent ?? "").join("");
    };
    assert.equal(await says((n) => (n.canvases = { canvases: [] })), "There is no canvas to open.");
    assert.equal(await says((n) => (n.reflect = { files: [] })), "It serves no file.");
    assert.equal(await says((n) => (n.canvases = { error: "no line" })), "The canvases could not be read.no line");
    assert.equal(await says((n) => (n.reflect = { error: "no line" })), "This agent could not be read.no line");
  }));
