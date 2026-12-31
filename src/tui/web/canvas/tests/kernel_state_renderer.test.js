import { test } from "node:test";
import assert from "node:assert/strict";
import { KernelVM, below, kernelShape, kindsOf, mount, rowsOf } from "../../../../lib/rust/crates/bundles/fantastic-core/src/kernel_state_renderer.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE KERNEL ROOT'S VIEW (#1464): its name, where its records are kept, its agents by kind.

const agent = (id, module, children = [], more = {}) => ({ id, handler_module: module, children, ...more });
/** A root's reflect with `kids` in its tree. */
const rootOf = (kids, more = {}) => ({ id: "top", display_name: "top", parent_id: null, workdir: "/srv/work", memory_store_id: "calls", store_id: "store", tree: agent("top", "kernel_state.tools", kids), ...more });
const STORE = agent("store", "file_bridge.tools", [agent("prompt", "file_bridge.tools", [], { root: "x" })], { root: "@state" });
const SIDE = agent("side", "sidebar.tools", [agent("list", "agents.tools")]);

/** The root `top`, whose reflect the test changes in place. */
function make(first) {
  const now = { reflect: first };
  const kernel = fakeKernel({ replies: { reflect: () => now.reflect } });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  return { now, kernel, page, ctx: { id: "top", agent: fakeAgent(kernel, "top"), page, reflect: { parent_id: null } } };
}
const reads = (m) => m.kernel.sent("top", "reflect").length;

test("the agents below the root, itself not, at any depth", () => {
  assert.deepEqual(below(rootOf([STORE, SIDE]).tree).map((a) => a.id), ["store", "prompt", "side", "list"]);
  assert.deepEqual([below(undefined), below(null), below({ children: "x" })], [[], [], []]);
});

test("the kinds: the most first, then by name; an agent with no kind is counted too", () => {
  const kinds = kindsOf([agent("a", "web.tools"), agent("b", "ai_chat.tools"), agent("c", null), agent("d", "web.tools"), agent("e", "mine")]);
  assert.deepEqual(kinds.map((k) => [k.name, k.count]), [["web", 2], ["ai_chat", 1], ["mine", 1], ["no kind", 1]]);
  assert.deepEqual(kinds.map((k) => k.module), ["web.tools", "ai_chat.tools", "mine", ""]);
});

test("the shape: the name, the work folder, the store, who keeps the records and where, the agent list", () => {
  const s = kernelShape(rootOf([STORE, SIDE], { display_name: "Home", description: "mine" }));
  assert.deepEqual([s.id, s.name, s.about, s.work, s.store, s.keeper, s.folder, s.ram, s.list, s.count], ["top", "Home", "mine", "/srv/work", "calls", "store", "@state", false, "list", 4]);
  assert.deepEqual([kernelShape(rootOf([])).keeper, kernelShape(rootOf([])).folder], ["store", ""], "its keeper is not in the tree: no folder is known");
  const bare = kernelShape({});
  assert.deepEqual([bare.name, bare.keeper, bare.ram, bare.count, bare.kinds], ["", "", false, 0, []], "a reply with nothing in it");
});

test("the facts: only what the reply answers; the state folder by its name, records nobody keeps in words", () => {
  const rows = (r) => rowsOf(kernelShape(r)).map((f) => [f.key, f.value]);
  assert.deepEqual(rows(rootOf([STORE], { display_name: "Home" })), [["id", "top"], ["work", "/srv/work"], ["store", "calls"], ["keeper", "store"], ["folder", "the state folder"]]);
  assert.deepEqual(rows({ id: "top", display_name: "top", parent_id: null }), [["keeper", "nobody: they are in memory only"]]);
  assert.deepEqual(rows({ id: "far", display_name: "far", parent_id: "top", root: "@state/far" }), [["folder", "@state/far"]], "a loader below the root names its folder");
});

test("the root is read whole, and again on an agent made, changed or gone and when the socket is back", async () => {
  const m = make(rootOf([STORE]));
  const vm = new KernelVM(m.ctx);
  await vm.start();
  assert.deepEqual(m.kernel.sent("top", "reflect"), [{ type: "reflect", detail: "full" }]);
  let n = 1;
  for (const type of ["agent_created", "agent_updated", "agent_deleted"]) {
    m.kernel.emit("top", { type, id: "x" });
    await flush();
    assert.equal(reads(m), ++n, type);
  }
  m.kernel.emit("top", { type: "reflect" });
  await flush();
  assert.equal(reads(m), n, "a copy of a call reads nothing");
  m.page.reconnect();
  await flush();
  assert.equal(reads(m), n + 1);
  vm.dispose();
});

test("the agent list of the tree tells of what changes further down; another list is followed instead", async () => {
  const m = make(rootOf([STORE, SIDE]));
  const vm = new KernelVM(m.ctx);
  await vm.start();
  assert.equal(m.kernel.watching("list"), 1);
  await flush();
  assert.equal(reads(m), 2, "what changed before the list was followed is read");
  m.kernel.emit("list", { type: "status_changed" });
  await flush();
  assert.equal(reads(m), 2, "only a change of the tree reads again");
  m.now.reflect = rootOf([STORE, agent("side", "sidebar.tools", [agent("list2", "agents.tools", [agent("deep", "web.tools")])])]);
  m.kernel.emit("list", { type: "tree_changed" });
  await flush();
  assert.deepEqual([vm.shown.value.count, m.kernel.watching("list"), m.kernel.watching("list2")], [5, 0, 1]);
  m.now.reflect = rootOf([]);
  m.kernel.emit("list2", { type: "tree_changed" });
  await flush();
  assert.equal(m.kernel.watching("list2"), 0, "no list in the tree: none is followed");
  vm.dispose();
});

test("what it follows ends with the view", async () => {
  const m = make(rootOf([SIDE]));
  const vm = new KernelVM(m.ctx);
  await vm.start();
  vm.dispose();
  assert.deepEqual([m.kernel.watching("top"), m.kernel.watching("list"), m.page.listening()], [0, 0, 0]);
});

test("the view: filled, changed, empty and refused", () =>
  withDom(async () => {
    const m = make(rootOf([STORE, SIDE], { display_name: "Home" }));
    const { body, unmount } = drawn(mount, m.ctx);
    await flush();
    const text = (part) => body.parts[part]?.textContent;
    const kinds = () => Object.keys(body.parts).filter((p) => p.startsWith("kind:"));
    assert.deepEqual([text("view-title"), text("fact:id"), text("fact:work"), text("fact:store"), text("fact:keeper"), text("fact:folder"), text("section-count")], ["Home", "top", "/srv/work", "calls", "store", "the state folder", "4"]);
    assert.deepEqual([kinds(), text("kind:file_bridge.tools")], [["kind:file_bridge.tools", "kind:agents.tools", "kind:sidebar.tools"], "file_bridge2"]);
    const kept = body.parts["kind:file_bridge.tools"];
    m.now.reflect = rootOf([STORE, SIDE, agent("s3", "file_bridge.tools")]);
    m.kernel.emit("top", { type: "agent_created", id: "s3" });
    await flush();
    assert.deepEqual([text("view-title"), text("fact:id"), text("section-count"), text("kind:file_bridge.tools")], ["top", undefined, "5", "file_bridge3"]);
    assert.equal(body.parts["kind:file_bridge.tools"], kept, "its line stays");
    m.now.reflect = rootOf([]);
    m.page.reconnect();
    await flush();
    assert.deepEqual([text("view-empty"), text("section-count"), text("fact:folder")], ["This kernel holds no other agent.", "0", undefined]);
    m.now.reflect = { error: "no such agent", reason: "not_found" };
    m.page.reconnect();
    await flush();
    assert.match(text("view-refused"), /no such agent/);
    assert.equal(text("view-title"), undefined);
    unmount();
  }));
