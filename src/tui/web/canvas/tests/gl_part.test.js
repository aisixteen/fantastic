import { test } from "node:test";
import assert from "node:assert/strict";
import { glPart, clearFollowsSkin, glOwner } from "../src/bundles/canvas/gl_host.js";
import { skinShown } from "./skin_stock.js";
import { signal } from "../src/client/vm.js";

// A GL PART (the background, a GL cell's renderer): a function, or a gl source that
// compiles to one taking (THREE, scene, t, onFrame, cleanup).

test("a_function_part_is_itself", () => {
  const fn = () => {};
  assert.equal(glPart(fn), fn);
});

test("a_gl_source_runs_with_the_five_arguments", () => {
  const part = glPart("scene.push([THREE.name, t.agent_id]); onFrame((x) => scene.push(x)); cleanup.push(() => scene.push('gone'));");
  assert.ok(part !== null);
  const scene = [];
  const frames = [];
  const cleanup = [];
  part({ name: "three" }, scene, { agent_id: "gl_1" }, (cb) => void frames.push(cb), cleanup);
  frames[0](0.5);
  cleanup[0]();
  assert.deepEqual(scene, [["three", "gl_1"], 0.5, "gone"]);
});

test("an_empty_or_broken_source_is_no_part", () => {
  const was = console.error;
  console.error = () => {};
  try {
    assert.equal(glPart(""), null);
    assert.equal(glPart("   "), null);
    assert.equal(glPart("}{"), null, "a syntax error: said, no part");
  } finally {
    console.error = was;
  }
});

// THE CLEAR COLOUR follows the skin; THE GL HOST is one, made on first ask (owned by the entrypoint).

test("the_clear_colour_is_set_now_and_again_when_the_skin_changes", () => {
  const skin = skinShown({ backdrop: "web" });
  const set = [];
  const stop = clearFollowsSkin({ setClearColor: (hex, alpha) => set.push([hex, alpha]) }, skin, null);
  assert.equal(set.length, 1, "set at once");
  assert.equal(skin.pick("day"), null);
  assert.equal(set.length, 2, "again on the skin change");
  assert.notDeepEqual(set[0], set[1]);
  stop();
  assert.equal(skin.pick("dark"), null);
  assert.equal(set.length, 2, "stopped: no more");
});

test("the_clear_is_see_through_while_the_background_shows_an_image", () => {
  const skin = skinShown({ backdrop: "web" });
  const shown = signal({ background: "drawn", source: "s", image: "" });
  const set = [];
  const stop = clearFollowsSkin({ setClearColor: (hex, alpha) => set.push(alpha) }, skin, { shown });
  shown.value = { background: "drawn", source: "", image: "u" };
  shown.value = { background: "drawn", source: "s", image: "" };
  stop();
  assert.deepEqual(set.map((a) => a === 0), [false, true, false]);
});

test("the_gl_owner_makes_one_host_on_the_first_ask_and_hands_it_the_skin", async () => {
  const skin = skinShown();
  const made = [];
  const owner = glOwner(skin, null, async (o) => {
    made.push(o);
    return { host: made.length };
  });
  assert.equal(owner.now(), null, "none before the first ask");
  const a = await owner.ensure({ bg: "bg" });
  const b = await owner.ensure({ bg: "other" });
  assert.equal(a, b);
  assert.equal(made.length, 1);
  assert.deepEqual([made[0].bg, made[0].skin === skin], ["bg", true]);
  assert.equal(owner.now(), a);
});
