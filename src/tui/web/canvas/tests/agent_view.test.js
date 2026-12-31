import { test } from "node:test";
import assert from "node:assert/strict";
import { ReadingVM, el, facts, head, mountView, pathText, reader, refusalOf, rights, rightsOf, section, settle } from "../src/client/agent_view.js";
import { wasCut } from "../src/client/ws.js";
import { El, drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// WHAT THE SMALL VIEWS SHARE (#1460): the reading of an agent's reflect, the rights it holds, the drawing that keeps
// what is there.

const CUT = { error: "the page's socket closed before the answer came", reason: "transport_error" };

/** A view-model over a fake kernel: agent `a`, child of `p`. */
function make(replies, options = {}) {
  const kernel = fakeKernel({ replies });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  const ctx = { id: "a", agent: fakeAgent(kernel, "a"), page, reflect: { parent_id: "p" } };
  return { kernel, page, ctx, vm: new ReadingVM(ctx, options) };
}

test("a refusal is said in its own words with its hint; a reading is none", () => {
  assert.equal(refusalOf({ id: "a" }), "");
  assert.equal(refusalOf({ error: null }), "");
  assert.equal(refusalOf({ error: "no", hint: "ask" }), "no — ask");
  assert.equal(refusalOf({ error: { code: 1 } }), '{"code":1}');
  assert.equal(refusalOf(null), "no answer");
  assert.equal(refusalOf("x"), "no answer");
});

test("an answer the socket cut off is told from a transport error an agent answered", () => {
  assert.equal(wasCut(CUT), true);
  assert.equal(wasCut({ error: "going down", reason: "draining" }), true);
  assert.equal(wasCut({ error: "permission denied", reason: "transport_error" }), false);
  assert.equal(wasCut(null), false);
});

test("the rights an agent holds, by the agents its lines name", () => {
  assert.deepEqual(rightsOf(undefined), []);
  assert.deepEqual(rightsOf([]), []);
  assert.deepEqual(
    rightsOf({
      files: { call: ["list", "read"] },
      $parent: { call: ["*"] },
      skin: { update: ["skin"] },
      canvas: { call: ["*"], create: { who: ["*"], what: { "exec_bridge.tools": { cwd: "*" }, "ai_chat.tools": {} } } },
      all: { create: { who: ["*"], what: "*" } },
    }),
    [
      { target: "files", call: ["list", "read"], update: [], create: [] },
      { target: "its parent", call: ["everything"], update: [], create: [] },
      { target: "skin", call: [], update: ["skin"], create: [] },
      { target: "canvas", call: ["everything"], update: [], create: ["exec_bridge.tools", "ai_chat.tools"] },
      { target: "all", call: [], update: [], create: ["everything"] },
    ],
  );
});

test("the reflect is read at the start, on the named events, on a change of the record and when the socket is back", async () => {
  const { kernel, page, vm } = make({ reflect: { n: 1 } }, { shape: (r) => r.n, args: { detail: "full" }, events: ["moved"] });
  assert.equal(vm.shown.value, null, "nothing is read before the start");
  await vm.start();
  assert.equal(vm.shown.value, 1);
  assert.deepEqual(kernel.sent("a"), [{ type: "reflect", detail: "full" }]);
  const asked = () => kernel.sent("a").length;
  kernel.emit("a", { type: "other" });
  kernel.emit("p", { type: "agent_updated", id: "b" });
  kernel.emit("p", { type: "agent_created", id: "a" });
  await flush();
  assert.equal(asked(), 1);
  for (const say of [() => kernel.emit("a", { type: "moved" }), () => kernel.emit("p", { type: "agent_updated", id: "a" }), () => page.reconnect()]) {
    const before = asked();
    say();
    await flush();
    assert.equal(asked(), before + 1);
  }
  vm.dispose();
  assert.equal(kernel.watching("a") + kernel.watching("p") + page.listening(), 0);
});

test("events that come while a read is on its way are one more read after it", async () => {
  const { kernel, vm } = make({}, { shape: (r) => r.n, events: ["moved"] });
  const done = vm.start();
  for (let i = 0; i < 5; i++) kernel.emit("a", { type: "moved" });
  assert.equal(kernel.held.length, 1);
  kernel.resolve("reflect", { n: 1 });
  await flush();
  assert.equal(vm.shown.value, 1);
  assert.equal(kernel.held.length, 1);
  kernel.resolve("reflect", { n: 2 });
  await done;
  assert.equal(vm.shown.value, 2);
  assert.equal(kernel.sent("a").length, 2);
});

test("a refusal takes the reading away, the next reading brings it back; an answer cut off changes nothing", async () => {
  let reply = { n: 1 };
  const { vm } = make({ reflect: () => reply }, { shape: (r) => r.n });
  await vm.start();
  reply = CUT;
  await vm.read();
  assert.deepEqual([vm.shown.value, vm.why.value], [1, ""]);
  reply = { error: "no line" };
  await vm.read();
  assert.deepEqual([vm.shown.value, vm.why.value], [null, "no line"]);
  reply = { n: 3 };
  await vm.read();
  assert.deepEqual([vm.shown.value, vm.why.value], [3, ""]);
});

test("a read asked anew drops the answer that is on its way", async () => {
  const waits = [];
  const got = [];
  const r = reader(() => new Promise((ok) => waits.push(ok)), (x) => got.push(x));
  const first = r.read();
  const second = r.anew();
  waits[1]("new");
  waits[0]("old");
  await Promise.all([first, second]);
  assert.deepEqual(got, ["new"]);
  await Promise.all([r.read(), waits[2]("next")]);
  assert.deepEqual(got, ["new", "next"]);
});

test("a rejected ask is read as an error; nothing is taken after the end", async () => {
  const got = [];
  await reader(() => Promise.reject(new Error("broke")), (x) => got.push(x)).read();
  assert.deepEqual(got, [{ error: "broke" }]);
  const { kernel, vm } = make({});
  const done = vm.start();
  vm.dispose();
  kernel.resolve("reflect", { n: 1 });
  await done;
  assert.equal(vm.shown.value, null);
});

test("an element takes attributes, a part, listeners, texts and lists; null and false are none", () =>
  withDom(() => {
    let hits = 0;
    const e = el("button", { class: "x", part: "go", title: null, hidden: false, disabled: true, onclick: () => hits++ }, "a", null, ["b", [el("i", {}, "c")]]);
    assert.deepEqual([...e.attrs], [["class", "x"], ["data-part", "go"], ["disabled", ""]]);
    assert.equal(e.textContent, "abc");
    e.click();
    assert.equal(hits, 1);
  }));

test("a new drawing keeps the elements that stay, writes what differs, and puts the rest in order", () =>
  withDom(() => {
    const root = new El("div");
    const row = (id, text, open = null) => el("li", { part: `row:${id}`, "aria-expanded": open }, text);
    settle(root, [el("h3", {}, "one"), row("a", "A", "false"), row("b", "B")]);
    const [title, a, b] = root.childNodes;
    settle(root, [el("h3", {}, "two"), row("c", "C"), row("b", "B"), row("a", "A2", "true")]);
    const now = root.childNodes;
    assert.deepEqual(now.map((n) => n.textContent), ["two", "C", "B", "A2"]);
    assert.equal(now[0], title);
    assert.equal(now[2], b);
    assert.equal(now[3], a);
    assert.equal(a.getAttribute("aria-expanded"), "true");
    settle(root, [row("a", "A2")]);
    assert.deepEqual(root.childNodes, [a]);
    assert.equal(a.hasAttribute("aria-expanded"), false);
    settle(root, [el("p", { part: "row:a" }, "P")]);
    assert.notEqual(root.childNodes[0], a, "another kind of element is another one");
  }));

test("the shapes: a head with its pills, facts, a section with its count, the rights", () =>
  withDom(() => {
    const root = new El("div");
    settle(root, [
      head({ title: "/srv", sub: "a folder", pills: [{ key: "state", text: "ready", tone: "ok" }] }),
      facts([{ key: "root", label: "Folder", value: pathText("/srv/work/") }]),
      section({ key: "rights", title: "Rights", count: 1 }, rights(rightsOf({ files: { call: ["list"] } }))),
    ]);
    const p = root.parts;
    assert.equal(p["view-title"].textContent, "/srv");
    assert.equal(p["pill:state"].textContent, "ready");
    assert.equal(p["fact:root"].textContent, "/srv/work/");
    assert.deepEqual(p["fact:root"].childNodes.map((n) => n.nodeName), ["#text", "WBR", "#text", "WBR", "#text"]);
    assert.equal(p["section-count"].textContent, "1");
    assert.equal(p["right:files"].textContent, "may calllist");
    assert.equal(rights([]).textContent, "It holds no right on another agent.");
  }));

test("a mounted view draws nothing before its reading, its reading, a refusal in its place, and leaves nothing behind", () =>
  withDom(async () => {
    let reply = { n: 1 };
    const { kernel, page, ctx } = make({ reflect: () => reply });
    const mount = (c) => mountView(c, new ReadingVM(c, { shape: (r) => r.n }), (n) => [el("p", { part: "n" }, String(n)), null]);
    const { body, unmount } = drawn(mount, ctx);
    assert.equal(body.parts["agent-view"].childNodes.length, 0);
    await flush();
    const was = body.parts.n;
    assert.equal(was.textContent, "1");
    reply = { n: 2 };
    kernel.emit("p", { type: "agent_updated", id: "a" });
    await flush();
    assert.equal(body.parts.n, was);
    assert.equal(was.textContent, "2");
    reply = { error: "no line" };
    page.reconnect();
    await flush();
    assert.equal(body.parts.n, undefined);
    assert.match(body.parts["view-refused"].textContent, /no line$/);
    unmount();
    assert.equal(body.childNodes.length, 0);
    assert.equal(kernel.watching("a") + kernel.watching("p") + page.listening(), 0);
  }));
