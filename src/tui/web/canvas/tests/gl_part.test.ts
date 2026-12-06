import { test } from "node:test";
import assert from "node:assert/strict";
import { glPart } from "../src/bundles/canvas/gl_host.ts";
import type { GlPart } from "../src/bundles/canvas/gl_host.ts";

// A GL PART (the background, a GL cell's renderer): a function, or a gl source that
// compiles to one taking (THREE, scene, t, onFrame, cleanup).

test("a_function_part_is_itself", () => {
  const fn: GlPart = () => {};
  assert.equal(glPart(fn), fn);
});

test("a_gl_source_runs_with_the_five_arguments", () => {
  const part = glPart("scene.push([THREE.name, t.agent_id]); onFrame((x) => scene.push(x)); cleanup.push(() => scene.push('gone'));");
  assert.ok(part !== null);
  const scene: unknown[] = [];
  const frames: Array<(t: number) => void> = [];
  const cleanup: Array<() => void> = [];
  part({ name: "three" }, scene, { agent_id: "gl_1" }, (cb) => void frames.push(cb), cleanup);
  frames[0]!(0.5);
  cleanup[0]!();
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
