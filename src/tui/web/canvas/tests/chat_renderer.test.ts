import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE CHAT RENDERER (#983): an exec job's end message is not the person's bubble; its JSON result is pretty-printed.

const JS = fileURLToPath(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8");
const from = src.indexOf("// pure\n");
const to = src.indexOf("// end pure");
assert.ok(from >= 0 && to > from, "the renderer marks its pure block");
type Obj = Record<string, unknown>;
const ctx = vm.createContext({});
vm.runInContext(`${src.slice(from, to)}\nthis.api = { shapeRows, thoughtsOf };`, ctx);
const api = (ctx as { api: { shapeRows(rows: unknown[]): Obj[]; thoughtsOf(rows: unknown[]): Map<number, Obj> } }).api;
const plain = (v: unknown): Obj[] => JSON.parse(JSON.stringify(v)) as Obj[];
const row = (id: number, role: string, head: string): Obj => ({ id, role, head, kind: "msg" });

test("an exec job's end message is muted, not the person's bubble, and its JSON is pretty-printed", () => {
  const head = '[exec job 7 ended] {"job_id":7,"status":"done","exit_code":0}';
  const out = plain(api.shapeRows([row(1, "user", head)]));
  assert.equal(out.length, 1);
  assert.equal(out[0]!["kind"], "msg");
  assert.equal(out[0]!["muted"], true, "drawn grey");
  assert.equal(out[0]!["text"], '[exec job 7 ended]\n{\n  "job_id": 7,\n  "status": "done",\n  "exit_code": 0\n}');
});

test("an exec end message whose result is not JSON stays as it is (still muted)", () => {
  const head = "[exec job 8 ended] it just stopped {not json";
  const out = plain(api.shapeRows([row(1, "user", head)]));
  assert.equal(out[0]!["muted"], true);
  assert.equal(out[0]!["text"], head);
});

test("a normal user message is still the person's bubble", () => {
  const out = plain(api.shapeRows([row(1, "user", "hello"), row(2, "user", "[from planner · msg 4] [exec job 7 ended] {}")]));
  assert.equal(out[0]!["muted"], undefined);
  assert.deepEqual([out[0]!["role"], out[0]!["text"]], ["user", "hello"]);
  assert.equal(out[1]!["muted"], undefined, "a message from another agent is not an exec end");
  assert.equal(out[1]!["sender"], "planner");
});

test("the head in the middle of a user text, or on an assistant row, is not an exec end", () => {
  const out = plain(api.shapeRows([row(1, "user", "see [exec job 7 ended] {}"), row(2, "assistant", '[exec job 7 ended] {"a":1}')]));
  assert.equal(out.length, 2);
  assert.equal(out[0]!["muted"], undefined, "mid-text: still the person's bubble");
  assert.deepEqual([out[0]!["role"], out[0]!["text"]], ["user", "see [exec job 7 ended] {}"]);
  assert.equal(out[1]!["muted"], undefined, "an assistant row is never muted");
  assert.equal(out[1]!["role"], "assistant");
});

test("a row whose thinking is EMPTY (the pass thought, text hidden, #973) gets no thought box; one with text keeps it", () => {
  const m = api.thoughtsOf([{ id: 1, thinking: "" }, { id: 2, thinking: "plan" }, { id: 3 }]);
  assert.equal(m.has(1), false, "an empty thinking draws no box");
  assert.equal(m.get(2)?.["text"], "plan");
  assert.equal(m.has(3), false);
});
