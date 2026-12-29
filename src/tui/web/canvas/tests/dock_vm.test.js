import { test } from "node:test";
import assert from "node:assert/strict";
import { members } from "../src/bundles/canvas/dock.js";
import { DockVM, GroupVM } from "../src/bundles/canvas/dock_vm.js";
import { fakeAgent, fakeKernel, fakePage, flush, memoryStorage } from "./testkit.js";

// THE DOCK'S VIEW-MODEL (#1100, MVVM): the groups' layouts as the kernel says them, what a drop
// sends, the column view's tree. The rules are `dock.test.js` and `dock_state.test.js`; here is
// the wiring, with the services faked.

const cell = (id, handler = "") => ({ id, display_name: `N${id}`, handler_module: handler, has_renderer: true, place: { x: 1, y: 2, w: 30, h: 20 } });
const cellsOf = (...ids) => new Map(ids.map((id) => [id, cell(id, id.startsWith("g") ? "view_group.tools" : "")]));
const tabs = (ids) => ({ kind: "tabs", active: 0, items: ids.map((id) => ({ kind: "leaf", id })) });

const make = (o = {}) => {
  const kernel = o.kernel ?? fakeKernel({ replies: { reflect: { layout: tabs(["a", "b"]) }, layout: {}, dock: {}, undock: {} } });
  const said = [];
  const told = [];
  const landed = [];
  const asked = [];
  let cells = cellsOf("g1", "a", "b", "c");
  const hits = o.hits ?? [];
  const dnd = { over: (x, y) => ({ id: "t", zone: "left" }), end: () => {}, hit: () => hits.shift() ?? null };
  const store = o.store ?? memoryStorage();
  const vm = new DockVM({
    ws: kernel,
    canvas: "c0",
    store,
    cells: () => cells,
    ask: async (p) => (asked.push(p), { id: "g9" }),
    toast: (t) => said.push(t),
    land: (items, x, y) => landed.push({ items, x, y }),
    group: async () => ({ handler_module: "view_group.tools" }),
    redraw: () => vm.track(cells),
    tell: (m) => told.push(m),
    dnd,
  });
  return { vm, kernel, said, told, landed, asked, store, setCells: (c) => (cells = c) };
};

test("a group's reflect is its layout; docked and marks follow, and the sidebar is told", async () => {
  const { vm, kernel, told } = make();
  assert.deepEqual([...vm.track(cellsOf("g1", "a", "b", "c"))], [], "no layout yet: nothing docked");
  await flush();
  assert.deepEqual([...vm.docked.value], [["a", "g1"], ["b", "g1"]]);
  assert.deepEqual(vm.marks.value, { a: "g1", b: "g1" });
  assert.deepEqual(told.at(-1), { a: "g1", b: "g1" });
  kernel.emit("g1", { type: "layout", layout: tabs(["a", "b", "c"]) });
  assert.deepEqual(vm.marks.value, { a: "g1", b: "g1", c: "g1" });
  vm.dispose();
  assert.equal(kernel.watching("g1"), 0, "dispose ends the group's watch");
});

// #1423: the answer of a `reflect` and an event of the group can cross
test("a group's reflect that an event overtook is read again, not taken over the event; of two reads the newer counts", async () => {
  const kernel = fakeKernel();
  const { vm } = make({ kernel });
  const answers = async (ids) => {
    kernel.resolve("reflect", { layout: tabs(ids) });
    await flush();
    return Object.keys(vm.marks.value);
  };
  const reads = () => kernel.sent("g1", "reflect").length;
  vm.track(cellsOf("g1", "a", "b", "c"));
  kernel.emit("g1", { type: "layout", layout: tabs(["a", "b", "c"]) });
  assert.deepEqual(await answers(["a", "b"]), ["a", "b", "c"]);
  assert.equal(reads(), 2);
  assert.deepEqual(await answers(["b", "c"]), ["b", "c"], "no event came meanwhile: this answer is taken");
  assert.equal(reads(), 2);
  vm.reread();
  vm.reread();
  assert.deepEqual(await answers(["a", "b"]), ["b", "c"], "a newer read is on its way");
  assert.deepEqual(await answers(["a", "c"]), ["a", "c"]);
  // the group left the canvas while it was read
  vm.reread();
  vm.track(cellsOf("a", "b", "c"));
  assert.deepEqual(await answers(["a", "b"]), []);
  vm.dispose();
});

test("a group gone from the cells is no longer watched; a member gone is swept once", async () => {
  const { vm, kernel } = make();
  vm.track(cellsOf("g1", "a", "b"));
  await flush();
  vm.track(cellsOf("g1", "a"));
  vm.track(cellsOf("g1", "a"));
  assert.deepEqual(kernel.sent("g1", "layout"), [{ type: "layout", layout: { kind: "leaf", id: "a" } }], "the sweep is written once");
  vm.track(cellsOf("a"));
  assert.equal(kernel.watching("g1"), 0);
  assert.deepEqual([...vm.docked.value], []);
});

// #1327: `layout` takes a tree, and nothing is left of this one; the canvas deletes a group whose
// layout names fewer than two members, alive or not
test("a group whose members are all gone, however many, is left with one name, so its canvas deletes it", async () => {
  let held = tabs(["a", "b", "d"]);
  const now = (next) => {
    held = next;
    kernel.emit("g1", { type: "layout", layout: held });
    return { layout: held };
  };
  const kernel = fakeKernel({
    replies: {
      reflect: () => ({ layout: held }),
      layout: (_, p) => now(p.layout),
      undock: (_, p) => now(tabs(members(held).filter((m) => m !== p.id))),
    },
  });
  const { vm, setCells } = make({ kernel });
  setCells(cellsOf("g1", "c"));
  vm.track(cellsOf("g1", "c"));
  await flush();
  assert.deepEqual(held, { kind: "leaf", id: "a" });
  assert.equal(kernel.sent("g1").filter((p) => p.type !== "reflect").length, 1, "written once");
});

test("a drop on a cell of a group docks it there; a refusal is said", async () => {
  const kernel = fakeKernel({ replies: { reflect: { layout: tabs(["a", "b"]) }, dock: { error: "no" } } });
  const { vm, said } = make({ kernel });
  vm.track(cellsOf("g1", "a", "b", "c"));
  await flush();
  await vm.drop("c", "a", "center");
  assert.deepEqual(kernel.sent("g1", "dock"), [{ type: "dock", id: "c", target: "a", zone: "center" }]);
  assert.deepEqual(said, ["✕ no"]);
});

test("a drop on a cell outside any group makes a group from the preset, and its layout is kept", async () => {
  const { vm, asked, kernel } = make({ kernel: fakeKernel({ replies: { reflect: {} } }) });
  vm.track(cellsOf("a", "c"));
  await vm.drop("c", "a", "left");
  assert.equal(asked.length, 1);
  assert.equal(asked[0].type, "create");
  assert.equal(asked[0].record.handler_module, "view_group.tools");
  assert.deepEqual(asked[0].meta, { x: 1, y: 2, w: 30, h: 20 });
  assert.deepEqual(vm.book.value.get("g9").items.map((x) => x.id), ["c", "a"]);
  assert.equal(kernel.sent("g9", "reflect").length, 0, "the group is not followed before its cell exists");
});

test("a drop that fails is said, not thrown", async () => {
  const { vm, said } = make({ kernel: fakeKernel({ replies: { reflect: {} } }) });
  vm.track(cellsOf("a", "c"));
  vm.group = async () => {
    throw new Error("socket down");
  };
  await vm.drop("c", "a", "left");
  assert.deepEqual(said, ["✕ socket down"]);
});

test("tree rows dropped on empty canvas leave their groups, then land; on a cell they dock", async () => {
  const hit = { id: "c", zone: "right", rect: {} };
  const { vm, kernel, landed } = make({ hits: [null, hit] });
  vm.track(cellsOf("g1", "a", "b", "c"));
  await flush();
  await vm.dropped([{ kind: "agent", id: "a" }], 5, 6);
  assert.deepEqual(kernel.sent("g1", "undock"), [{ type: "undock", id: "a" }]);
  assert.deepEqual(landed, [{ items: [{ kind: "agent", id: "a" }], x: 5, y: 6 }]);
  await vm.dropped([{ kind: "agent", id: "b" }], 1, 1);
  assert.equal(kernel.sent("g1", "dock").length, 0, "b is in g1 and c is a lone cell: a new group, not a dock");
});

test("a member dragged out of a group's box leaves it and lands where it was dropped", async () => {
  const { vm, kernel, landed } = make();
  vm.track(cellsOf("g1", "a", "b"));
  await flush();
  await vm.out({ id: "a", x: 7, y: 8 });
  assert.deepEqual(kernel.sent("g1", "undock"), [{ type: "undock", id: "a" }]);
  assert.deepEqual(landed, [{ items: [{ kind: "agent", id: "a" }], x: 7, y: 8 }]);
});

test("the hovered zone is what the dnd shows; end clears it", () => {
  const { vm } = make();
  vm.over(3, 4);
  assert.deepEqual(vm.hover.value, { id: "t", zone: "left" });
  vm.end();
  assert.equal(vm.hover.value, null);
});

test("the column view: a tree of the shown cells, kept in storage on an edit, null when not col", () => {
  const { vm, store } = make();
  assert.equal(vm.colsOn.value, false);
  vm.columns(["a", "b"]);
  assert.equal(vm.colsOn.value, true);
  assert.deepEqual(vm.colTree.value.items.map((x) => x.id), ["a", "b"]);
  const first = vm.colTree.value;
  vm.columns(["a", "b"]);
  assert.equal(vm.colTree.value, first, "the same cells: the same tree");
  vm.editColumns({ kind: "tabs", active: 1, items: first.items });
  assert.equal(JSON.parse(store.getItem("fantastic:canvas:c0:columns")).active, 1);
  vm.columns(["a", "b", "c"]);
  assert.deepEqual(vm.colTree.value.items.map((x) => x.id ?? "tabs"), ["tabs", "c"]);
  vm.columns(null);
  assert.equal(vm.colsOn.value, false);
  vm.columns(["a", "b"]);
  assert.equal(vm.colTree.value.items.length, 2, "a new start reads what was kept: tabs of a, b");
});

test("a drop inside the column tree edits it and sends nothing", async () => {
  const { vm, kernel } = make();
  vm.columns(["a", "b", "c"]);
  await vm.drop("c", "a", "center");
  assert.equal(vm.colTree.value.items.length, 2);
  assert.equal(kernel.calls.length, 0);
});

test("a group's own view: its reflect, then each layout event; an edit is its `layout` verb", async () => {
  const kernel = fakeKernel({ replies: { layout: {} } });
  const g = new GroupVM({ agent: fakeAgent(kernel, "g1"), reflect: { layout: tabs(["a", "b"]) } });
  assert.deepEqual(g.tree.value.items.map((x) => x.id), ["a", "b"]);
  kernel.emit("g1", { type: "layout", layout: tabs(["b", "c"]) });
  assert.deepEqual(g.tree.value.items.map((x) => x.id), ["b", "c"]);
  kernel.emit("g1", { type: "other" });
  assert.deepEqual(g.tree.value.items.map((x) => x.id), ["b", "c"]);
  g.edit(tabs(["c", "b"]));
  assert.deepEqual(kernel.sent("g1", "layout"), [{ type: "layout", layout: tabs(["c", "b"]) }]);
  g.dispose();
  assert.equal(kernel.watching("g1"), 0);
});

// AN EDIT OF THIS PAGE AND THE GROUP'S NEWS ABOUT IT (#1423): the group answers `layout` and says it on its inbox too;
// what it says of an older edit comes after a newer one was made. The test settles the calls, in each order.
const picked = (active) => ({ ...tabs(["a", "b", "c"]), active });
const ownView = () => {
  const kernel = fakeKernel();
  const page = fakePage();
  const g = new GroupVM({ agent: fakeAgent(kernel, "g1"), reflect: { layout: picked(0) }, onReconnect: page.onReconnect });
  const says = (layout) => kernel.emit("g1", { type: "layout", layout });
  const answers = async (type, value) => {
    kernel.resolve(type, value);
    await flush();
  };
  return { kernel, page, g, says, answers, reads: () => kernel.sent("g1", "reflect").length };
};

test("two edits: the news of the first does not bring it back, in whatever order the events and the answers come", async () => {
  const event = (n) => ({ says }) => says(picked(n));
  const answer = (n) => ({ answers }) => answers("layout", { layout: picked(n), alone: false });
  const orders = {
    "no event of the first": [answer(1), event(2), answer(2)],
    "each event with its answer": [event(1), answer(1), event(2), answer(2)],
    "the answers alone": [answer(1), answer(2)],
    "an event of the first, then the answers": [event(1), answer(1), answer(2)],
  };
  for (const [order, steps] of Object.entries(orders)) {
    const v = ownView();
    v.g.edit(picked(1));
    v.g.edit(picked(2));
    assert.equal(v.g.tree.value.active, 2, `${order}: the last pick shows at once`);
    for (const [i, step] of steps.entries()) {
      await step(v);
      assert.equal(v.g.tree.value.active, 2, `${order}: after step ${i + 1}`);
    }
    assert.deepEqual(v.kernel.sent("g1", "layout").map((p) => p.layout.active), [1, 2], "each edit is told to the group");
  }
});

// the group works on two calls at once: told both, it may say the older one last, and hold it
test("edits made while one is unanswered are told after its answer, only the newest of them", async () => {
  const { kernel, g, says, answers } = ownView();
  const told = () => kernel.sent("g1", "layout").map((p) => p.layout.active);
  for (const n of [1, 0, 1, 2]) g.edit(picked(n));
  assert.deepEqual(told(), [1]);
  says(picked(1));
  await answers("layout", { layout: picked(1) });
  assert.deepEqual(told(), [1, 2], "the two between are not told");
  assert.equal(g.tree.value.active, 2);
  says(picked(2));
  await answers("layout", { layout: picked(2) });
  assert.equal(g.tree.value.active, 2);
  g.edit(picked(0));
  assert.deepEqual(told(), [1, 2, 0], "none is unanswered: it is told at once");
});

test("the last edit is told even when the view is gone before the first is answered", async () => {
  const { kernel, g, answers } = ownView();
  g.edit(picked(1));
  g.edit(picked(2));
  g.dispose();
  await answers("layout", { layout: picked(1) });
  assert.deepEqual(kernel.sent("g1", "layout").map((p) => p.layout.active), [1, 2]);
});

test("a reflect asked before an edit does not replace it: it is read again, and that answer is taken", async () => {
  for (const editFirst of [false, true]) {
    const { page, g, answers, reads } = ownView();
    page.reconnect();
    g.edit(picked(1));
    const order = editFirst ? ["layout", "reflect"] : ["reflect", "layout"];
    for (const type of order) {
      await answers(type, { layout: picked(type === "layout" ? 1 : 0) });
      assert.equal(g.tree.value.active, 1, `after the ${type}, the edit answered ${editFirst ? "before" : "after"} the reflect`);
    }
    assert.equal(reads(), 2, "read again once the edit is answered");
    await answers("reflect", { layout: picked(2) });
    assert.equal(g.tree.value.active, 2);
  }
});

test("a reconnect while an edit is unanswered: the group is read once it is answered", async () => {
  const { page, g, answers, reads } = ownView();
  g.edit(picked(1));
  page.reconnect();
  await answers("layout", { layout: picked(1) });
  assert.equal(g.tree.value.active, 1);
  assert.equal(reads(), 1);
  await answers("reflect", { layout: picked(2) });
  assert.equal(g.tree.value.active, 2);
});

test("a change by someone else is shown: at once after the edit was answered, with the answer when it came before it", async () => {
  const { g, says, answers } = ownView();
  g.edit(picked(1));
  says(picked(1));
  says(tabs(["c", "a"]));
  assert.equal(g.tree.value.active, 1, "the edit is unanswered: the page's own tree stays");
  await answers("layout", { layout: picked(1) });
  assert.deepEqual(members(g.tree.value), ["c", "a"], "it came after the edit's own event, so it is the newer");
  says(tabs(["b", "a"]));
  assert.deepEqual(members(g.tree.value), ["b", "a"]);
});

test("a read overtaken by an event is read again, not drawn over it", async () => {
  const { page, g, says, answers, reads } = ownView();
  page.reconnect();
  says(picked(2));
  await answers("reflect", { layout: picked(0) });
  assert.equal(g.tree.value.active, 2);
  assert.equal(reads(), 2);
  await answers("reflect", { layout: picked(2) });
  assert.equal(g.tree.value.active, 2);
  assert.equal(reads(), 2, "no news came meanwhile: that answer is the last");
});

test("an edit that is refused, or cut off with the socket, goes back to what the group last said", async () => {
  const refusals = { refused: { error: "no", reason: "bad_arg" }, cut: { error: "the page's socket closed", reason: "transport_error" } };
  for (const [how, refusal] of Object.entries(refusals)) {
    const { g, says, answers } = ownView();
    g.edit(picked(1));
    assert.equal(g.tree.value.active, 1, `${how}: drawn at once`);
    await answers("layout", refusal);
    assert.equal(g.tree.value.active, 0, how);
    // what the group said meanwhile is what it goes back to
    g.edit(picked(1));
    says(picked(2));
    await answers("layout", refusal);
    assert.equal(g.tree.value.active, 2, how);
    // the first of two refused: the second stays, and is what the group holds
    g.edit(picked(0));
    g.edit(picked(1));
    await answers("layout", refusal);
    assert.equal(g.tree.value.active, 1, how);
    await answers("layout", { layout: picked(1) });
    assert.equal(g.tree.value.active, 1, how);
  }
});

test("an edit answered after the view is gone changes nothing and reads nothing", async () => {
  const { page, g, answers, reads } = ownView();
  g.edit(picked(1));
  page.reconnect();
  g.dispose();
  await answers("layout", { layout: picked(2) });
  assert.equal(g.tree.value.active, 1);
  assert.equal(reads(), 0);
});

// #1327: a `layout` event sent while the socket was down never comes
test("a reconnect reads each followed group's layout again, for the canvas and the group's own view; a cut read changes nothing", async () => {
  let reply = { layout: tabs(["a", "b"]) };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const { vm } = make({ kernel });
  const page = fakePage();
  const g = new GroupVM({ agent: fakeAgent(kernel, "g1"), reflect: reply, onReconnect: page.onReconnect });
  vm.track(cellsOf("g1", "a", "b", "c"));
  await flush();
  const back = async () => {
    vm.reread();
    page.reconnect();
    await flush();
    return [Object.keys(vm.marks.value), g.tree.value.items.map((x) => x.id)];
  };
  reply = { layout: tabs(["b", "c"]) };
  assert.deepEqual(await back(), [["b", "c"], ["b", "c"]]);
  reply = { error: "the page's socket closed", reason: "transport_error" };
  assert.deepEqual(await back(), [["b", "c"], ["b", "c"]]);
  g.dispose();
  assert.equal(page.listening(), 0);
});
