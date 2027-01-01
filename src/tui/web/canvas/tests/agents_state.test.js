import { test } from "node:test";
import assert from "node:assert/strict";
import { fakeAgent, fakeClock, fakeKernel, fakePage, flush } from "./testkit.js";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";

// THE AGENT LIST'S STATE CHANGES (#923): what the list's handlers change in its state (a restore from
// its host, a fold, an open folder, the watches, a selected agent leaving the tree, an event of its
// agent), as the renderer's pure functions. The browser e2e checks one wiring per control.

// compared as plain JSON
const plain = (v) => JSON.parse(JSON.stringify(v));

test("a restore for another view, or no restore, changes nothing", () => {
  assert.equal(api.restoredInto({}, null, "me"), null);
  assert.equal(api.restoredInto({}, { type: "state" }, "me"), null);
  assert.equal(api.restoredInto({}, { type: "restore", to: "other", state: { selected: "a" } }, "me"), null);
  assert.notEqual(api.restoredInto({}, { type: "restore", to: "me", state: {} }, "me"), null, "to this view");
  assert.notEqual(api.restoredInto({}, { type: "restore", state: {} }, "me"), null, "to no one: every view");
});

test("a restore naming the agent the host shows selects it and no file; nothing else is touched", () => {
  assert.deepEqual(plain(api.restoredInto({ selected: "x" }, { type: "restore", state: { selected: "a" } }, "me")), { selected: "a", selPath: "" });
});

test("a restore with selected \"\" asks for the first agent row, only when nothing is selected", () => {
  assert.deepEqual(plain(api.restoredInto({ selected: "" }, { type: "restore", state: { selected: "" } }, "me")), { first: true });
  assert.deepEqual(plain(api.restoredInto({ selected: "a" }, { type: "restore", state: { selected: "" } }, "me")), {});
  assert.deepEqual(plain(api.restoredInto({ selected: "" }, { type: "restore", state: {} }, "me")), {}, "no selected key: no first pick");
});

test("a restore with a kept state brings back the folds, the open folders, the files switch and full", () => {
  const r = api.restoredInto({}, { type: "restore", state: { folded: { a: true, b: false }, open: { src: true }, filesOn: true, full: true } }, "me");
  assert.deepEqual(plain(r), { folded: { a: true }, open: { src: true }, filesOn: true, full: true });
  const bare = api.restoredInto({}, { type: "restore", state: { folded: {} } }, "me");
  assert.deepEqual(plain(bare), { folded: {}, open: {}, filesOn: false, full: false }, "a kept state with nothing on: all off");
});

test("a flip turns a flag on and off again, and leaves the others and the old map alone", () => {
  const m = { a: true };
  const on = api.flipped(m, "b");
  assert.deepEqual(plain(on), { a: true, b: true });
  assert.deepEqual(plain(api.flipped(on, "b")), { a: true, b: false });
  assert.deepEqual(plain(api.flipped(m, "a")), { a: false });
  assert.deepEqual(m, { a: true });
  assert.deepEqual(plain(api.flipped(undefined, "x")), { x: true });
});

test("a selected agent that left the tree: nothing selected and the first row picked; one still there, or none, stands", () => {
  const tree = { id: "root", children: [{ id: "a", children: [] }] };
  assert.deepEqual(plain(api.treeLost("gone", tree)), { selected: "", first: true });
  assert.equal(api.treeLost("a", tree), null);
  assert.equal(api.treeLost("", tree), null);
  assert.equal(api.treeLost("gone", null), null, "no tree read: nothing to judge");
});

test("the watches: the folders wanted and not held start, those held and not wanted end", () => {
  assert.deepEqual(plain(api.watchPlan([".", "src"], { ".": true, old: true })), { add: ["src"], drop: ["old"] });
  assert.deepEqual(plain(api.watchPlan([], { ".": true })), { add: [], drop: ["."] }, "files off: every watch ends");
  assert.deepEqual(plain(api.watchPlan(["."], {})), { add: ["."], drop: [] });
  assert.deepEqual(plain(api.watchPlan(["."], { ".": true })), { add: [], drop: [] });
});

const ST = { selected: "", status: { a: "thinking" }, lines: {}, lists: { ".": [], src: [] }, open: { lib: true, docs: false } };
const NONE = { tree: false, inquiries: false, dirs: {} };

test("an event: a new phase or line is drawn at once; a repeated phase or an unknown event is nothing", () => {
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "status_changed", agent: "b", phase: "streaming" })), { status: { a: "thinking", b: "streaming" } });
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "status_changed", agent: "a", phase: "idle" })), { status: {} }, "idle: at rest");
  assert.equal(api.heardInto(ST, NONE, { type: "status_changed", agent: "a", phase: "thinking" }), null, "the same phase");
  assert.equal(api.heardInto(ST, NONE, { type: "status_changed", agent: "z", phase: "idle" }), null, "idle for one at rest");
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "line_summary_changed", agent: "a", text: "hi", ts: 5 })), { lines: { a: { text: "hi", ts: 5 } } });
  assert.equal(api.heardInto(ST, NONE, { type: "nope" }), null);
  assert.equal(api.heardInto(ST, NONE, { type: "tree_changed", error: "x" }), null, "a copy of a refused call");
});

test("an event that needs a read: the tree, the inquiries, or the folder that holds a changed entry, added to what is due", () => {
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "tree_changed" })), { due: { tree: true, inquiries: false, dirs: {} } });
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "inquiries_changed" })), { due: { tree: false, inquiries: true, dirs: {} } });
  const files = api.heardInto(ST, { tree: true, inquiries: false, dirs: { ".": true } }, { type: "files_changed", path: "src/a.ts", change: "added" });
  assert.deepEqual(plain(files), { due: { tree: true, inquiries: false, dirs: { ".": true, src: true } } });
  const unlisted = api.heardInto(ST, NONE, { type: "files_changed", path: "lib/a.ts", change: "removed" });
  assert.deepEqual(plain(unlisted), { due: { tree: false, inquiries: false, dirs: {} } }, "a folder the view does not list is not read");
  const came = (path, change) => Object.keys(plain(api.heardInto(ST, NONE, { type: "files_changed", path, change })).due.dirs);
  assert.deepEqual(came("lib", "added"), [".", "lib"], "an open folder that came is read too");
  assert.deepEqual([came("lib", "removed"), came("docs", "added")], [["."], ["."]], "one that went, or is closed, is not");
  const held = { tree: false, inquiries: false, dirs: {} };
  api.heardInto(ST, held, { type: "tree_changed" });
  assert.deepEqual(held, NONE, "what is due is not changed in place");
});

test("something is due when the tree, the inquiries or a folder wait to be read", () => {
  assert.equal(api.isDue(NONE), false);
  assert.equal(api.isDue({ tree: true, inquiries: false, dirs: {} }), true);
  assert.equal(api.isDue({ tree: false, inquiries: true, dirs: {} }), true);
  assert.equal(api.isDue({ tree: false, inquiries: false, dirs: { ".": true } }), true);
});

// THE VIEW-MODEL (#1100): `AgentsVM` fed by its agent's replies and events and by the bus, with no DOM.
const TREE = { id: "root", children: [{ id: "lead", children: [{ id: "files", children: [] }] }, { id: "mem", children: [] }] };
const REPLIES = {
  tree: { id: "root", display_name: "demo", tree: TREE },
  chats: { tree: ["lead"] },
  inquiries: { inquiries: [{ asker: "lead", text: "go?", ts: 0, re: "q1" }] },
  reflect: { phases: { lead: "thinking" }, files_root: "/w/proj", files_id: "files" },
  list: { files: [{ name: "a.txt", path: "a.txt", type: "file" }] },
  watch_path: {},
  unwatch_path: {},
};
function bus() {
  const posts = [];
  const ears = [];
  return {
    posts,
    ears,
    post: (topic, msg) => void posts.push([topic, msg]),
    on: (topic, fn) => (ears.push([topic, fn]), () => ears.splice(ears.findIndex((e) => e[1] === fn), 1)),
    say: (msg) => ears.forEach(([, fn]) => fn(msg)),
  };
}
const make = (replies = REPLIES) => {
  const kernel = fakeKernel({ replies });
  const b = bus();
  const clock = fakeClock(30000);
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: b, id: "agents", page: {}, clock });
  return { kernel, bus: b, clock, vm };
};

test("the view-model says ready, reads its tree, chats, questions and phases, and shows them", async () => {
  const { kernel, bus: b, vm } = make();
  assert.deepEqual(b.posts, [["sidebar", { from: "agents", type: "ready" }]]);
  await flush();
  assert.deepEqual(kernel.sent("agents").map((p) => p.type).sort(), ["chats", "inquiries", "reflect", "tree"]);
  assert.deepEqual(vm.rows.value.map((r) => `${r.id}:${r.depth}:${r.state ? r.state.kind : ""}`), ["lead:0:ask"]);
  assert.deepEqual(vm.pins.value.map((r) => r.kind + ":" + (r.id ?? r.name)), ["agent:files", "project:proj"]);
  assert.deepEqual(vm.waiting.value, [{ asker: "lead", who: "lead", text: "go?", age: "now", re: "q1" }]);
  assert.deepEqual(b.posts.slice(1), [["sidebar", { from: "agents", type: "asks", count: 1 }]], "the host is told how many questions are open");
});

test("the host's restore selects what it shows; a pick says select", async () => {
  const { bus: b, vm } = make();
  await flush();
  b.say({ type: "restore", state: { selected: "lead" } });
  assert.equal(vm.selected.value, "lead");
  assert.equal(b.posts.length, 2, "a restore says nothing back");
  vm.select("mem");
  assert.deepEqual(b.posts.slice(2).map(([, m]) => m), [{ from: "agents", type: "select", id: "mem" }]);
});

test("a file opened on the canvas says open_file, a folder open_dir, and is the row selected until an agent is picked (#1100)", async () => {
  const { bus: b, vm } = make();
  await flush();
  vm.select("mem");
  vm.openOnCanvas("docs/a.md", false);
  assert.deepEqual([vm.selected.value, vm.selPath.value], ["", "docs/a.md"]);
  vm.openOnCanvas("docs", true);
  assert.deepEqual(b.posts.slice(3).map(([, m]) => m), [
    { from: "agents", type: "open_file", path: "docs/a.md" },
    { from: "agents", type: "open_dir", path: "docs" },
  ]);
  vm.select("mem");
  assert.deepEqual([vm.selected.value, vm.selPath.value], ["mem", ""]);
});

test("a host showing nothing: the first chat row is selected, as a click would", async () => {
  const { bus: b, vm } = make();
  await flush();
  b.say({ type: "restore", state: { selected: "" } });
  assert.equal(vm.selected.value, "lead");
  assert.deepEqual(b.posts.at(-1)[1], { from: "agents", type: "select", id: "lead" });
});

// #1327: the host starts on an agent the compact list has no row for (a top-level agent with no AI below it)
test("at the start the host shows an agent with no row: the list picks its first chat; a row, a pin, or no chat: as the host said", () => {
  const rows = [{ kind: "agent", id: "lead", chat: true }, { kind: "agent", id: "files", chat: false }, { kind: "file", id: "mem" }];
  assert.equal(api.startsOnFirst("mem", rows, "root"), true);
  assert.equal(api.startsOnFirst("lead", rows, "root"), false, "it has a row");
  assert.equal(api.startsOnFirst("files", rows, "root"), false, "a tool's row");
  assert.equal(api.startsOnFirst("", rows, "root"), false, "the host named none");
  assert.equal(api.startsOnFirst("mem", [{ kind: "agent", id: "files", chat: false }], "root"), false, "no chat to pick");
});

const selects = (b) => b.posts.filter(([, m]) => m.type === "select").map(([, m]) => m.id);
const shows = (b, id) => b.say({ type: "restore", state: { selected: id } });

test("the list starts on its first chat when the host shows an agent it has no row for, before or after its tree is read", async () => {
  // the host says it first (the tree is not read yet)
  const early = make();
  shows(early.bus, "mem");
  assert.deepEqual(selects(early.bus), [], "nothing before the tree");
  await flush();
  assert.equal(early.vm.selected.value, "lead");
  assert.deepEqual(selects(early.bus), ["lead"], "said as a click is");
  // the host says it after the tree was read
  const late = make();
  await flush();
  shows(late.bus, "mem");
  assert.deepEqual([late.vm.selected.value, selects(late.bus)], ["lead", ["lead"]]);
});

test("the host shows an agent the list has a row for, a pinned one, or the list has no chat: the host's stands", async () => {
  for (const id of ["lead", "files"]) {
    const { bus: b, vm } = make();
    await flush();
    shows(b, id);
    assert.deepEqual([vm.selected.value, selects(b)], [id, []], id);
  }
  const none = make({ ...REPLIES, chats: { tree: [] } });
  await flush();
  shows(none.bus, "mem");
  assert.deepEqual([none.vm.selected.value, selects(none.bus), none.vm.first.value], ["mem", [], false], "no chat: as today");
  // the whole tree is on: the agent has a row, and it is the one marked
  const full = make();
  await flush();
  full.vm.toggleFull();
  shows(full.bus, "mem");
  assert.deepEqual([full.vm.selected.value, selects(full.bus)], ["mem", []]);
});

test("only at the start: not after the person picked or opened a file, not a second time, not after a reconnect", async () => {
  const picked = make();
  await flush();
  picked.vm.select("lead");
  shows(picked.bus, "mem");
  assert.deepEqual([picked.vm.selected.value, selects(picked.bus)], ["mem", ["lead"]], "the person's pick was the only select");
  const opened = make();
  await flush();
  opened.vm.openOnCanvas("docs/a.md", false);
  shows(opened.bus, "mem");
  assert.deepEqual(selects(opened.bus), []);
  // decided once: the host shows the agent again later (the picked one was deleted), and the socket comes back
  const kernel = fakeKernel({ replies: REPLIES });
  const page = fakePage();
  const b = bus();
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: b, id: "agents", page, clock: fakeClock(0) });
  await flush();
  shows(b, "mem");
  assert.deepEqual(selects(b), ["lead"]);
  shows(b, "mem");
  page.reconnect();
  await flush();
  assert.deepEqual([vm.selected.value, selects(b)], ["mem", ["lead"]]);
  vm.dispose();
});

test("a fold, the files switch and full each say the kept state; files on watch and read the root", async () => {
  const { kernel, bus: b, vm } = make();
  await flush();
  vm.fold("lead");
  vm.toggleFull();
  vm.setFiles(true);
  assert.deepEqual(b.posts.slice(2).map(([, m]) => m.state), [
    { folded: { lead: true }, open: {}, filesOn: false, full: false },
    { folded: { lead: true }, open: {}, filesOn: false, full: true },
    { folded: { lead: true }, open: {}, filesOn: true, full: true },
  ]);
  await flush();
  assert.deepEqual(kernel.sent("agents", "watch_path"), [{ type: "watch_path", path: "." }]);
  assert.deepEqual(vm.lists.value, { ".": [{ name: "a.txt", path: "a.txt", type: "file" }] });
  vm.setFiles(false);
  assert.deepEqual(kernel.sent("agents", "unwatch_path"), [{ type: "unwatch_path", path: "." }]);
});

test("a tree_changed reads the tree again; one heard during the read is read once right after", async () => {
  const { kernel, vm } = make();
  await flush();
  vm.heard({ type: "tree_changed" });
  vm.heard({ type: "tree_changed" });
  vm.heard({ type: "tree_changed" });
  await flush();
  await flush();
  assert.equal(kernel.sent("agents", "tree").length, 3, "the first read, the event's read, one read for those heard meanwhile");
});

// #223: the rows follow the kernel's tree as it changes, and a branch the person folded stays folded
test("a tree_changed draws the agents made, renamed, moved and deleted, and what was folded stays folded (#223)", async () => {
  const chat = (id, children = [], name = id) => ({ id, display_name: name, children });
  let tree = { id: "root", children: [chat("lead", [chat("w1")]), chat("w2"), chat("old")] };
  const { vm } = make({
    tree: () => ({ id: "root", tree }),
    chats: { tree: ["lead", "w1", "w2", "old", "fresh"] },
    inquiries: { inquiries: [] },
    reflect: { phases: {} },
  });
  await flush();
  const rows = () => vm.rows.value.map((r) => `${r.id}:${r.name}:${r.depth}:${r.below}`);
  assert.deepEqual(rows(), ["lead:lead:0:0", "w1:w1:1:0", "w2:w2:0:0", "old:old:0:0"]);
  vm.fold("lead");
  assert.deepEqual(rows(), ["lead:lead:0:1", "w2:w2:0:0", "old:old:0:0"]);
  // lead is renamed, w2 moves under it, old is deleted, fresh is made
  tree = { id: "root", children: [chat("lead", [chat("w1"), chat("w2")], "the lead"), chat("fresh")] };
  vm.heard({ type: "tree_changed" });
  await flush();
  assert.deepEqual(rows(), ["lead:the lead:0:2", "fresh:fresh:0:0"], "still folded, over the two agents it holds now");
  vm.fold("lead");
  assert.deepEqual(rows(), ["lead:the lead:0:0", "w1:w1:1:0", "w2:w2:1:0", "fresh:fresh:0:0"]);
  vm.dispose();
});

test("the clock's minute draws the ages again; dispose ends the watch, the bus and the clock", async () => {
  const { kernel, bus: b, clock, vm } = make();
  await flush();
  assert.equal(vm.waiting.value[0].age, "now");
  clock.tick(60000);
  assert.equal(vm.waiting.value[0].age, "2m");
  vm.dispose();
  assert.equal(kernel.watching("agents"), 0);
  assert.equal(b.ears.length, 0);
  assert.equal(clock.pending(), 0);
});

test("the page's socket came back: the tree, chats, phases and questions are read again", async () => {
  const kernel = fakeKernel({ replies: REPLIES });
  const page = fakePage();
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: bus(), id: "agents", page, clock: fakeClock(0) });
  await flush();
  page.reconnect();
  await flush();
  assert.deepEqual(["tree", "chats", "reflect", "inquiries"].map((t) => kernel.sent("agents", t).length), [2, 2, 2, 2]);
  vm.dispose();
  assert.equal(page.listening(), 0);
});

// #1327: the kernel keeps its watches in memory only
test("a reconnect watches the open folders again, then reads them", async () => {
  const kernel = fakeKernel({ replies: { tree: { tree: null }, chats: { tree: [] }, reflect: {}, inquiries: { inquiries: [] }, list: { files: [] }, watch_path: {} } });
  const page = fakePage();
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "list"), bus: { on: () => () => {}, post() {} }, id: "list", page, clock: fakeClock() });
  vm.setFiles(true);
  await flush();
  kernel.calls.length = 0;
  page.reconnect();
  await flush();
  assert.deepEqual(kernel.sent("list").filter((p) => p.path !== undefined), [{ type: "watch_path", path: "." }, { type: "list", path: "." }]);
  vm.dispose();
});

// an open folder is remembered over a reload and a change of the project folder: while it is not there
// no error stays under the list, and it is open when it is back; a folder the disk refuses to read is
// still told
test("an open folder that is not there leaves no error and stays open; any other refusal is shown", async () => {
  const gone = { error: "path 'src' does not exist", reason: "not_found", path: "src" };
  let src = { files: [] };
  const list = (_, p) => structuredClone(p.path === "src" ? src : { files: [{ name: "docs", path: "docs", type: "dir" }] });
  const { bus: b, vm } = make({ ...REPLIES, list, watch_path: {}, unwatch_path: {} });
  vm.setFiles(true);
  await flush();
  src = { error: "src: permission denied", reason: "transport_error" };
  vm.toggleDir("src");
  await flush();
  assert.deepEqual([vm.open.value.src, vm.error.value], [true, "files: src: permission denied"]);
  vm.toggleDir("src");
  vm.error.value = "";
  src = gone;
  b.say({ type: "restore", state: { folded: {}, open: { src: true }, filesOn: true } });
  await flush();
  assert.deepEqual([vm.open.value.src, vm.error.value], [true, ""]);
  src = { files: [{ name: "a.ts", path: "src/a.ts", type: "file" }] };
  vm.heard({ type: "files_changed", path: "src", change: "added" });
  await flush();
  assert.deepEqual(vm.lists.value.src.map((f) => f.name), ["a.ts"], "it came: its entries are read");
  vm.dispose();
});

// the files agent's record names another folder (`update_agent {id, root}`): its parent hears
// `agent_updated`, so the agent list publishes `tree_changed`
test("the files agent serves another folder: the list takes its name, and watches and reads every open folder again", async () => {
  const replies = { ...REPLIES, watch_path: {}, unwatch_path: {} };
  const { kernel, vm } = make(replies);
  vm.setFiles(true);
  vm.toggleDir("src");
  await flush();
  assert.deepEqual(vm.pins.value.filter((r) => r.kind === "project").map((r) => r.name), ["proj"]);
  kernel.calls.length = 0;
  vm.heard({ type: "tree_changed" });
  await flush();
  assert.deepEqual(kernel.sent("agents").filter((p) => p.path !== undefined), [], "the same folder: no file list is read again");
  replies.reflect = { ...REPLIES.reflect, files_root: "/w/other" };
  replies.list = { files: [{ name: "b.txt", path: "b.txt", type: "file" }] };
  kernel.calls.length = 0;
  vm.heard({ type: "tree_changed" });
  await flush();
  assert.deepEqual(vm.pins.value.filter((r) => r.kind === "project").map((r) => r.name), ["other"]);
  assert.deepEqual(vm.lists.value["."], [{ name: "b.txt", path: "b.txt", type: "file" }]);
  for (const path of [".", "src"]) {
    const sent = kernel.sent("agents").filter((p) => p.path === path).map((p) => p.type);
    assert.deepEqual(sent, ["watch_path", "list"], `${path}: watched on the new folder, then read`);
  }
  vm.dispose();
});

// A LISTING IS WHAT THE FOLDER HELD WHEN IT WAS ASKED FOR (#1424): the disk and the answers, held by the test
const disk = (names) => {
  const held = [];
  const at = { names, hold: false };
  const files = () => ({ files: at.names.map((n) => ({ name: n, path: n, type: "file" })) });
  const list = () => {
    const r = files();
    return at.hold ? new Promise((done) => held.push(() => done(r))) : r;
  };
  return { at, held, list };
};
const shownIn = (vm) => (vm.lists.value["."] ?? []).map((f) => f.name);

test("a listing asked before a file came and answered after a later one does not take the file away (#1424)", async () => {
  const d = disk(["a.md"]);
  const replies = { ...REPLIES, list: d.list };
  const { vm } = make(replies);
  vm.setFiles(true);
  await flush();
  d.at.hold = true;
  replies.reflect = { ...REPLIES.reflect, files_root: "/w/other" };
  vm.heard({ type: "tree_changed" }); // another folder is served: it is listed again
  await flush();
  assert.equal(d.held.length, 1, "a listing is out");
  d.at.names = ["a.md", "late.md"];
  vm.heard({ type: "files_changed", path: "late.md", change: "added" });
  await flush();
  assert.equal(d.held.length, 2, "the event asks for another");
  d.held[1]();
  await flush();
  assert.deepEqual(shownIn(vm), ["a.md", "late.md"]);
  d.held[0]();
  await flush();
  assert.deepEqual(shownIn(vm), ["a.md", "late.md"], "the older answer draws nothing");
  vm.dispose();
});

test("a folder opened is followed before it is listed: a file made in between is in the listing (#1424)", async () => {
  const d = disk(["a.md"]);
  let armed = () => {};
  const { vm } = make({ ...REPLIES, list: d.list, watch_path: () => new Promise((done) => (armed = () => done({}))) });
  vm.setFiles(true);
  await flush();
  d.at.names = ["a.md", "late.md"]; // no watch yet: no event tells of it
  armed();
  await flush();
  assert.deepEqual(shownIn(vm), ["a.md", "late.md"]);
  vm.dispose();
});

test("a file that comes while a folder's first listing is out is read (#1424)", async () => {
  const d = disk(["a.md"]);
  const { vm } = make({ ...REPLIES, list: d.list });
  d.at.hold = true;
  vm.setFiles(true);
  await flush();
  d.at.names = ["a.md", "late.md"];
  d.at.hold = false;
  vm.heard({ type: "files_changed", path: "late.md", change: "added" });
  await flush();
  d.held.forEach((answer) => answer());
  await flush();
  assert.deepEqual(shownIn(vm), ["a.md", "late.md"]);
  vm.dispose();
});

// ─── a folder shown among the files (#1374) ───────────────────────

test("show_dir: the folder and every folder above it open, the others stay; not for another list, not another message", () => {
  assert.deepEqual(plain(api.shownDir({ docs: true, old: false }, { type: "show_dir", path: "plots/out/run 1" }, "me")), {
    filesOn: true,
    open: { docs: true, old: false, plots: true, "plots/out": true, "plots/out/run 1": true },
    selPath: "plots/out/run 1",
  });
  assert.deepEqual(plain(api.shownDir({}, { type: "show_dir", path: "", to: "me" }, "me")), { filesOn: true, open: {}, selPath: "" });
  assert.equal(api.shownDir({}, { type: "show_dir", path: "plots", to: "other" }, "me"), null);
  assert.equal(api.shownDir({}, { type: "show_dir" }, "me"), null);
  assert.equal(api.shownDir({}, { type: "restore", state: {} }, "me"), null);
  assert.equal(api.shownDir({}, null, "me"), null);
});

test("the page shows a folder: the files turn on, its folders are read and watched, its row is marked, the agent stays selected", async () => {
  const { kernel, bus: b, vm } = make();
  await flush();
  b.say({ type: "restore", state: { selected: "lead" } });
  b.say({ type: "show_dir", to: "agents", path: "plots/out" });
  await flush();
  assert.equal(vm.filesOn.value, true);
  assert.deepEqual(plain(vm.open.value), { plots: true, "plots/out": true });
  assert.equal(vm.selPath.value, "plots/out");
  assert.equal(vm.selected.value, "lead");
  const sent = kernel.sent("agents").filter((p) => p.type === "list" || p.type === "watch_path").map((p) => `${p.type} ${p.path}`).sort();
  assert.deepEqual(sent, ["list .", "list plots", "list plots/out", "watch_path .", "watch_path plots", "watch_path plots/out"]);
  // the list keeps what it shows now, as after a click on a folder
  assert.deepEqual(b.posts[b.posts.length - 1][1].state.open, { plots: true, "plots/out": true });
});

// #1312: an agent's picture is picked in one place, and the list answers the page's other views with it
test("an agent's picture: an AI agent's, the files agent's, any other agent's; the list answers for the agents its short form has a row for, once it read them", async () => {
  const row = (id, tag, chat) => ({ id, tag, chat });
  const [ai, folder, tool] = [api.pictureOf(row("lead", "ai_chat", true), false, "generic"), api.pictureOf(row("files", "file_bridge", false), true), api.pictureOf(row("mem", "sqlite_store", false), false)];
  assert.equal(new Set([ai, folder, tool]).size, 3, "three pictures");
  assert.deepEqual(ai, { robot: "generic" }, "an AI agent's is its robot");
  assert.deepEqual(api.pictureOf(row("lead", "ai_chat", true), true, "generic"), ai, "an AI agent is drawn as one whatever else it is");
  let of = null, off = 0;
  const kernel = fakeKernel({ replies: REPLIES });
  const page = { faces: (fn) => ((of = fn), () => void off++) };
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: bus(), id: "agents", page, clock: fakeClock(30000) });
  assert.deepEqual(["lead", "gone"].map(of), [undefined, undefined], "not known before the tree is read");
  await flush();
  assert.deepEqual(["lead", "files", "mem", "gone"].map(of), [ai, folder, null, null], "the chat, the pinned files agent; no row, no picture");
  vm.toggleFull();
  assert.deepEqual(["lead", "files", "mem", "gone"].map(of), [ai, folder, null, null], "the whole tree switched on changes no picture: mem has a row now, and still none");
  assert.notEqual(tool, "");
  vm.fold("lead");
  vm.setFilter("zzz");
  assert.equal(of("files"), folder, "a fold or the filter takes no picture away");
  vm.dispose();
  assert.equal(off, 1, "the list that went answers no more");
});

// #1487: a chat's picture is its robot
test("a chat's robot has the colour the list's agent names, the plain one without it, and the mood of the row's state", async () => {
  let of = null;
  const kernel = fakeKernel({ replies: { ...REPLIES, reflect: { robots: { lead: "guard" } } } });
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: bus(), id: "agents", page: { faces: (fn) => ((of = fn), () => {}) }, clock: fakeClock(30000) });
  await flush();
  assert.deepEqual(of("lead"), { robot: "guard" });
  vm.dispose();
  const moods = [null, { kind: "ask" }, { kind: "active", label: "writing" }, { kind: "active", label: "retrying" }, { kind: "active", label: "thinking" }, { kind: "active", label: "waiting" }, { kind: "done" }, { kind: "failed" }, { kind: "paused" }].map(api.moodOf);
  assert.deepEqual(moods, ["idle", "asks", "writing", "retrying", "thinking", "waiting", "done", "failed", "idle"]);
});

// #1312: a list whose reflect was refused still answers, with no files agent to pin
test("the list answers for its rows when its reflect was refused: the tree alone, no files agent", async () => {
  let of = null;
  const kernel = fakeKernel({ replies: { ...REPLIES, reflect: { error: "reflect: not allowed" } } });
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: bus(), id: "agents", page: { faces: (fn) => ((of = fn), () => {}) }, clock: fakeClock(30000) });
  assert.equal(of("lead"), undefined);
  await flush();
  assert.deepEqual(["lead", "mem"].map(of), [{ robot: "generic" }, null]);
  vm.dispose();
});
