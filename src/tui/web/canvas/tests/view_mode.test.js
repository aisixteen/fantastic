import { test } from "node:test";
import assert from "node:assert/strict";
import { DEFAULT_MODE, cameraAfterCol, fitSelect, guestKey, pickedAfterDelete, SWITCH_H, effectiveMode, fitRect, fitTarget, modeKey, readMode, selectedBy, writeMode } from "../src/bundles/canvas/view_mode.js";

// THE VIEW SWITCH `fit | col | spatial` (#905): fit by default; the browser keeps the choice;
// portrait width forces col; fit shows the selected agent, the first one at the start.

const memory = () => {
  const data = new Map();
  return { data, getItem: (k) => data.get(k) ?? null, setItem: (k, v) => void data.set(k, v) };
};

test("fit is the default, with no memory or a store that fails", () => {
  assert.equal(DEFAULT_MODE, "fit");
  assert.equal(readMode(memory(), "c"), "fit");
  assert.equal(readMode(null, "c"), "fit");
  const broken = {
    getItem: () => {
      throw new Error("denied");
    },
    setItem: () => {
      throw new Error("denied");
    },
  };
  assert.equal(readMode(broken, "c"), "fit");
  assert.doesNotThrow(() => writeMode(broken, "c", "col"));
});

test("fit fills the pane less the switch's strip, and refits when the pane changes", () => {
  assert.deepEqual(fitRect(900, 700), { x: 0, y: SWITCH_H, width: 900, height: 700 - SWITCH_H });
  assert.deepEqual(fitRect(1200, 700), { x: 0, y: SWITCH_H, width: 1200, height: 700 - SWITCH_H }, "a column hidden: the wider pane");
  assert.deepEqual(fitRect(0, 10), { x: 0, y: SWITCH_H, width: 0, height: 0 }, "never negative");
});

test("fit shows the first agent at the start, then the one the list selects", () => {
  assert.equal(fitTarget(null, ["a", "b"]), "a");
  assert.equal(fitTarget(null, []), null);
  assert.equal(fitTarget("b", ["a", "b"]), "b");
  assert.equal(fitTarget("elsewhere", ["a"]), "elsewhere", "an agent that is no cell still shows");
  assert.equal(selectedBy({ type: "select", id: "chat1", from: "agents" }), "chat1");
  for (const m of [null, "x", {}, { type: "select" }, { type: "select", id: "" }, { type: "select_file", path: "a" }, { type: "ready" }]) assert.equal(selectedBy(m), null);
});

test("a guest is mounted under its own key; a select of the canvas, the sidebar or the list itself is ignored", () => {
  assert.equal(guestKey("sidebar"), "guest:sidebar");
  const sel = (id) => ({ type: "select", id });
  assert.equal(fitSelect(sel("chat1"), "agents", false, ["cv", "sidebar"]), "chat1");
  assert.equal(fitSelect(sel("sidebar"), "agents", false, ["cv", "sidebar"]), null, "the page's own agent");
  assert.equal(fitSelect(sel("cv"), "agents", false, ["cv", "sidebar"]), null, "the canvas itself");
  assert.equal(fitSelect(sel("agents"), "agents", false, ["cv", "sidebar"]), null, "the list itself");
});

test("a select from another tab or from nobody changes nothing", () => {
  assert.equal(fitSelect({ type: "select", id: "chat1" }, "agents", true, []), null);
  assert.equal(fitSelect({ type: "select", id: "chat1" }, null, false, []), null);
});

test("leaving col gives spatial its camera back (or the plain one)", () => {
  assert.deepEqual(cameraAfterCol({ z: 0.5, ox: 10, oy: -20 }), { z: 0.5, ox: 10, oy: -20 });
  assert.deepEqual(cameraAfterCol(null), { z: 1, ox: 0, oy: 0 });
});

test("a deleted guest is no longer picked: fit falls back to the first cell", () => {
  assert.equal(pickedAfterDelete("g", "g"), null);
  assert.equal(pickedAfterDelete("g", "other"), "g");
  assert.equal(pickedAfterDelete(null, "g"), null);
});
