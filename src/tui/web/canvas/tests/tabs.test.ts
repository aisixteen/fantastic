import { test } from "node:test";
import assert from "node:assert/strict";
import { reorderTab, selectTab, shownIn, tabInto, tabSetsOf, untab } from "../src/bundles/canvas/tabs.ts";

test("a tree row dropped on a cell makes two tabs, a second cell three", () => {
  const two = tabInto({}, "chat", "files");
  assert.deepEqual(two, { chat: { tabs: ["chat", "files"], active: "files" } });
  const three = tabInto(two, "files", "term");
  assert.deepEqual(three, { chat: { tabs: ["chat", "files", "term"], active: "term" } });
  assert.equal(shownIn(three, "term"), "chat");
  assert.equal(shownIn(three, "other"), "other");
});

test("a cell with tabs dropped on another brings all of them", () => {
  const a = tabInto({}, "a", "a2");
  const both = tabInto(tabInto(a, "b", "b2"), "a", "b");
  assert.deepEqual(both, { a: { tabs: ["a", "a2", "b", "b2"], active: "b" } });
});

test("no duplicate: an agent already shown is selected or moved, never doubled", () => {
  const s = tabInto(tabInto({}, "chat", "files"), "chat", "term");
  assert.deepEqual(tabInto(s, "chat", "files"), { chat: { tabs: ["chat", "files", "term"], active: "files" } });
  const moved = tabInto(s, "other", "files");
  assert.deepEqual(moved, { chat: { tabs: ["chat", "term"], active: "term" }, other: { tabs: ["other", "files"], active: "files" } });
  assert.deepEqual(tabInto({}, "chat", "chat"), {});
});

test("a tab dragged out is its own cell again; one left is no frame", () => {
  const s = tabInto(tabInto({}, "chat", "files"), "chat", "term");
  const out = untab(s, "chat", "files");
  assert.deepEqual(out, { chat: { tabs: ["chat", "term"], active: "term" } });
  assert.deepEqual(untab(out, "term", "term"), {});
  assert.deepEqual(untab(out, "chat", "nope"), out);
});

test("the host leaving hands its frame to the next tab, with the active one kept", () => {
  const s = selectTab(tabInto(tabInto({}, "chat", "files"), "chat", "term"), "term", "chat");
  assert.deepEqual(untab(s, "files", "chat"), { files: { tabs: ["files", "term"], active: "files" } });
});

test("select and reorder stay inside the strip and keep the host first", () => {
  const s = tabInto(tabInto({}, "chat", "files"), "chat", "term");
  assert.equal(selectTab(s, "files", "term").chat?.active, "term");
  assert.deepEqual(selectTab(s, "chat", "nope"), s);
  assert.deepEqual(reorderTab(s, "chat", "term", 0).chat?.tabs, ["chat", "term", "files"]);
  assert.deepEqual(reorderTab(s, "chat", "files", 9).chat?.tabs, ["chat", "term", "files"]);
  assert.deepEqual(reorderTab(s, "chat", "chat", 2), s);
});

test("tab sets round-trip through their wire form, and a malformed one is dropped", () => {
  const s = tabInto(tabInto({}, "chat", "files"), "chat", "term");
  assert.deepEqual(tabSetsOf(JSON.parse(JSON.stringify(s))), s);
  assert.deepEqual(tabSetsOf({ chat: { tabs: ["chat", "files"], active: "gone" } }), { chat: { tabs: ["chat", "files"], active: "chat" } });
  assert.deepEqual(tabSetsOf({ chat: { tabs: ["files", "chat"] } }), {});
  assert.deepEqual(tabSetsOf({ chat: { tabs: ["chat"] } }), {});
  assert.deepEqual(tabSetsOf({ a: { tabs: ["a", "x"] }, b: { tabs: ["b", "x"] } }), { a: { tabs: ["a", "x"], active: "a" } });
  assert.deepEqual(tabSetsOf([1]), {});
  assert.deepEqual(tabSetsOf(null), {});
});
