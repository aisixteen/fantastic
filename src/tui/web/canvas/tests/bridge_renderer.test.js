import { test } from "node:test";
import assert from "node:assert/strict";
import { BridgeVM, PAGE, bridgeShape, folderOf, listing, mount, touched } from "../../../../lib/rust/crates/bundles/fantastic-file/src/bridge_renderer.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE FILE BRIDGE'S OWN VIEW (#1460): the folder it serves, its allowed paths, whether it only reads, the entries.

const REFLECT = { root: "/srv/work/served", readonly: false, allow_count: 1, tree: { allow: ["."] } };
const FILES = {
  ".": [{ name: "b.txt", type: "file", size: 612 }, { name: "docs", type: "dir" }, { name: "a.txt", type: "file", size: 5 }],
  docs: [{ name: "deep", type: "dir" }, { name: "x.md", type: "file", size: 2048 }],
  "docs/deep": [{ name: "y.md", type: "file", size: 1 }],
};

/** A bridge `fb`, child of `p`, whose `reflect` and folders the test changes in place. */
function make(place = "served") {
  const now = { reflect: REFLECT, files: structuredClone(FILES) };
  const kernel = fakeKernel({
    replies: {
      reflect: () => now.reflect,
      list: (_t, p) => (now.files[p.path] ? { path: p.path, files: now.files[p.path] } : { error: `${p.path} is not here`, reason: "not_found" }),
      watch_path: {},
      unwatch_path: {},
    },
  });
  const opened = [];
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn), open: (t) => opened.push(t), stat: async () => [place === null ? null : { path: place, dir: true }] };
  const ctx = { id: "fb", agent: fakeAgent(kernel, "fb"), page, reflect: { parent_id: "p" } };
  return { now, kernel, page, ctx, opened };
}
async function started(place) {
  const m = make(place);
  const vm = new BridgeVM(m.ctx);
  void vm.start();
  await flush();
  return { ...m, vm };
}
const names = (f) => f.rows.map((r) => r.name);
const paths = (kernel, type) => kernel.sent("fb", type).map((p) => p.path);

test("the facts of a bridge: its folder, its paths, whether it only reads", () => {
  assert.deepEqual(bridgeShape(REFLECT), { root: "/srv/work/served", name: "served", readonly: false, allow: ["the whole folder"], count: 1, broken: "" });
  const some = bridgeShape({ ...REFLECT, readonly: true, allow_count: 2, tree: { allow: ["./docs/", "a.txt"] } });
  assert.deepEqual([some.readonly, some.allow], [true, ["docs", "a.txt"]]);
  assert.deepEqual(bridgeShape({ root: "/", readonly: false, allow_count: 0, tree: {} }), { root: "/", name: "/", readonly: false, allow: [], count: 0, broken: "" });
  assert.equal(bridgeShape({ ...REFLECT, tree: {} }).allow, null, "a reply with the count alone names no path");
  assert.equal(bridgeShape({ ...REFLECT, root_error: "outside" }).broken, "outside");
});

test("a listing: folders first, then by name; a refusal says why", () => {
  assert.deepEqual(listing({ files: FILES["."] }).entries.map((f) => f.name), ["docs", "a.txt", "b.txt"]);
  assert.deepEqual(listing({ error: "no", hint: "ask" }), { entries: [], why: "no — ask" });
  assert.deepEqual(listing({}), { entries: [], why: "" });
});

test("a folder is drawn a page at a time", () => {
  const files = Array.from({ length: PAGE + 30 }, (_, i) => ({ name: `f${String(i).padStart(4, "0")}`, type: "file", size: -1 }));
  const lists = { "": listing({ files }) };
  const first = folderOf("", lists, [], {});
  assert.deepEqual([first.rows.length, first.count, first.more, first.rows[0].size], [PAGE, PAGE + 30, 30, ""]);
  assert.deepEqual([folderOf("", lists, [], { "": 2 * PAGE }).rows.length, folderOf("", lists, [], { "": 2 * PAGE }).more], [PAGE + 30, 0]);
  assert.equal(folderOf("x", lists, [], {}), null, "not listed yet");
});

test("an event lists again the folder it happened in, and the path itself when it is shown", () => {
  assert.deepEqual(touched({ type: "changed", path: "a.txt" }, ["", "docs"]), [""]);
  assert.deepEqual(touched({ type: "changed", path: "docs" }, ["", "docs"]), ["", "docs"]);
  assert.deepEqual(touched({ type: "changed", path: "other/x" }, ["", "docs"]), []);
  assert.deepEqual(touched({ type: "list", path: "docs" }, ["", "docs"]), [], "a copy of a call is no change");
});

test("the folder is followed, then listed; a folder opens in place, is followed too, and closes with what is in it", async () => {
  const { kernel, vm } = await started();
  assert.deepEqual(kernel.sent("fb").map((p) => p.type), ["reflect", "watch_path", "list"]);
  assert.deepEqual(names(vm.folder.value), ["docs", "a.txt", "b.txt"]);
  assert.deepEqual(vm.folder.value.rows.map((r) => r.size), ["", "5 bytes", "612 bytes"]);
  vm.toggle("docs");
  await flush();
  vm.toggle("docs/deep");
  await flush();
  assert.deepEqual(names(vm.folder.value.rows[0].inside.rows[0].inside), ["y.md"]);
  assert.deepEqual(paths(kernel, "watch_path"), [".", "docs", "docs/deep"]);
  vm.toggle("docs");
  assert.equal(vm.folder.value.rows[0].inside, null);
  await flush();
  assert.deepEqual(paths(kernel, "unwatch_path"), ["docs", "docs/deep"]);
  vm.dispose();
  await flush();
  assert.deepEqual(paths(kernel, "unwatch_path"), ["docs", "docs/deep", "."]);
});

test("a folder opened and shut at once: its watch is answered before it is let go; opened again, it stays", async () => {
  const m = make();
  const asked = [];
  m.ctx.agent = { ...m.ctx.agent, call: (p) => (p.type === "watch_path" && p.path === "docs" ? (m.kernel.call("fb", p), new Promise((ok) => asked.push(ok))) : m.kernel.call("fb", p)) };
  const vm = new BridgeVM(m.ctx);
  void vm.start();
  await flush();
  vm.toggle("docs");
  vm.toggle("docs");
  await flush();
  assert.deepEqual(paths(m.kernel, "unwatch_path"), []);
  asked[0]({});
  await flush();
  assert.deepEqual(paths(m.kernel, "unwatch_path"), ["docs"]);
  vm.toggle("docs");
  vm.toggle("docs");
  vm.toggle("docs");
  for (const ok of asked) ok({});
  await flush();
  assert.deepEqual(paths(m.kernel, "unwatch_path"), ["docs"], "the open folder is not let go");
  vm.dispose();
});

test("a change on disk is listed again; a watch another page let go is asked for again", async () => {
  const { now, kernel, vm } = await started();
  now.files["."].push({ name: "c.txt", type: "file", size: 1 });
  kernel.emit("fb", { type: "changed", path: "c.txt", kind: "added" });
  await flush();
  assert.deepEqual(names(vm.folder.value), ["docs", "a.txt", "b.txt", "c.txt"]);
  now.files["."].pop();
  kernel.emit("fb", { type: "unwatch_path", path: "." });
  await flush();
  assert.deepEqual(paths(kernel, "watch_path"), [".", "."]);
  assert.deepEqual(names(vm.folder.value), ["docs", "a.txt", "b.txt"], "what came meanwhile is read");
  kernel.emit("fb", { type: "unwatch_path", path: "docs" });
  await flush();
  assert.equal(paths(kernel, "watch_path").length, 2, "a folder not shown here is not followed");
});

test("another folder or other paths in the record: the facts follow, and the entries are followed and listed anew", async () => {
  const { now, kernel, vm } = await started();
  now.reflect = { ...REFLECT, readonly: true };
  kernel.emit("p", { type: "agent_updated", id: "fb" });
  await flush();
  assert.equal(vm.shown.value.readonly, true);
  assert.equal(kernel.sent("fb", "list").length, 1, "the same folder is not listed again");
  now.reflect = { ...REFLECT, root: "/srv/other" };
  now.files["."] = [{ name: "o.txt", type: "file", size: 1 }];
  kernel.emit("p", { type: "agent_updated", id: "fb" });
  await flush();
  assert.equal(vm.shown.value.name, "other");
  assert.deepEqual(names(vm.folder.value), ["o.txt"]);
});

test("the page's socket came back: the folders are followed and listed again", async () => {
  const { kernel, page, vm } = await started();
  vm.toggle("docs");
  await flush();
  page.reconnect();
  await flush();
  assert.deepEqual(paths(kernel, "watch_path"), [".", "docs", ".", "docs"]);
  assert.deepEqual(paths(kernel, "list"), [".", "docs", ".", "docs"]);
  vm.dispose();
  assert.equal(kernel.watching("fb") + kernel.watching("p") + page.listening(), 0);
});

test("the page's place of the folder was not heard: it is asked again when the socket is back", async () => {
  const m = make();
  const answers = [null, { path: "served", dir: true }];
  m.page.stat = async () => [answers.shift()];
  const vm = new BridgeVM(m.ctx);
  void vm.start();
  await flush();
  assert.equal(vm.place.value, null);
  m.page.reconnect();
  await flush();
  assert.equal(vm.place.value, "served");
  m.page.reconnect();
  await flush();
  assert.equal(vm.place.value, "served", "known: not asked again");
  vm.dispose();
});

test("a deleted agent is asked nothing more", async () => {
  const m = make();
  m.ctx.agent.gone = () => true;
  const vm = new BridgeVM(m.ctx);
  void vm.start();
  await flush();
  vm.dispose();
  assert.deepEqual(paths(m.kernel, "unwatch_path"), []);
});

const open = async (m) => {
  const d = drawn(mount, m.ctx);
  await flush();
  return d;
};

test("the view: the facts and the entries; a folder's button opens it, a file's opens the file on the page", () =>
  withDom(async () => {
    const m = make();
    const { body, unmount } = await open(m);
    const p = () => body.parts;
    assert.equal(p()["view-title"].textContent, "served");
    assert.equal(p()["pill:access"].textContent, "Read and write");
    assert.equal(p()["fact:root"].textContent, "/srv/work/served");
    assert.equal(p()["fact:allow"].textContent, "the whole folder");
    assert.equal(p()["section-count"].textContent, "3");
    assert.equal(p()["entry:docs"].getAttribute("aria-expanded"), "false");
    const was = p()["entry:docs"];
    was.click();
    await flush();
    assert.equal(p()["entry:docs"], was, "the button pressed is the one that stays");
    assert.equal(was.getAttribute("aria-expanded"), "true");
    p()["entry:docs/x.md"].click();
    assert.deepEqual(m.opened, [{ path: "served/docs/x.md" }]);
    unmount();
    assert.equal(body.childNodes.length, 0);
  }));

test("a file that became a folder of the same name: a press opens the folder in place", () =>
  withDom(async () => {
    const m = make();
    const { body } = await open(m);
    body.parts["entry:a.txt"].click();
    assert.deepEqual(m.opened, [{ path: "served/a.txt" }]);
    m.now.files["."] = [{ name: "a.txt", type: "dir" }];
    m.now.files["a.txt"] = [{ name: "in.md", type: "file", size: 1 }];
    m.kernel.emit("fb", { type: "changed", path: "a.txt" });
    await flush();
    body.parts["entry:a.txt"].click();
    await flush();
    assert.equal(m.opened.length, 1);
    assert.ok(body.parts["entry:a.txt/in.md"]);
    assert.equal(body.parts["entry:a.txt"].getAttribute("title"), "a.txt", "a cut name is whole in its title");
  }));

test("a folder the page's own files do not hold: its files are no buttons", () =>
  withDom(async () => {
    const m = make(null);
    const { body } = await open(m);
    assert.equal(body.parts["entry:a.txt"].nodeName, "DIV");
    assert.equal(body.parts["entry:docs"].nodeName, "BUTTON");
  }));

test("an empty folder, no allowed path, a folder that is not served and a refusal each say so", () =>
  withDom(async () => {
    const says = async (change) => {
      const m = make();
      change(m.now);
      const { body } = await open(m);
      return [body.parts["view-empty"], body.parts["view-refused"]].map((e) => e?.textContent ?? "").join("");
    };
    assert.equal(await says((n) => (n.files["."] = [])), "This folder is empty.");
    assert.equal(await says((n) => (n.reflect = { ...REFLECT, allow_count: 0, tree: {} })), "No path is allowed, so this agent shows no file.");
    assert.equal(await says((n) => (n.reflect = { ...REFLECT, root_error: "outside" })), "This folder is not served.outside");
    assert.equal(await says((n) => delete n.files["."]), "This folder could not be listed.. is not here");
    assert.equal(await says((n) => (n.reflect = { error: "no line" })), "This agent could not be read.no line");
  }));

test("a press on Show more draws the next page", () =>
  withDom(async () => {
    const m = make();
    m.now.files["."] = Array.from({ length: PAGE + 1 }, (_, i) => ({ name: `f${String(i).padStart(4, "0")}`, type: "file", size: 1 }));
    const { body } = await open(m);
    assert.equal(body.parts["more:"].textContent, "Show 1 more");
    body.parts["more:"].click();
    assert.equal(body.parts["more:"], undefined);
    assert.ok(body.parts[`entry:f0${PAGE}`]);
  }));
