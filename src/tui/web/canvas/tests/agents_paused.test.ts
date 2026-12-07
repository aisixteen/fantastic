import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// A PAUSED CHAT (#219) in the agent list: its published phase `paused` draws the II badge on the
// muted colours, a greyed face and a plain ring; a resume with nothing held leaves it at rest.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8");
const ctx = vm.createContext({});
vm.runInContext(`${src.replace(/^export function mount/m, "function mount")}\nthis.api = { stateOf, outlineOf };`, ctx);
type State = { kind: string; label: string; glyph: string };
const api = (ctx as unknown as { api: { stateOf(phase: unknown, asks: boolean): State; outlineOf(kind: string): string } }).api;

test("paused: the II badge, the word paused, a plain ring", () => {
  const s = api.stateOf("paused", false);
  assert.deepEqual({ ...s }, { kind: "paused", label: "paused", glyph: "II" });
  assert.equal(api.outlineOf(s.kind), "ol");
});

test("paused is drawn muted: the badge on text-subtle, the face grey, the ring subtle", () => {
  assert.match(src, /\.badge\.paused\{display:grid;background:var\(--fc-color-text-subtle\);color:var\(--fc-color-accent-on\)\}/);
  assert.match(src, /\.r \.gl\.paused \.face\{filter:grayscale\(1\) opacity\(\.6\)\}/);
  assert.match(src, /\.r \.gl\.paused\{--olc:var\(--fc-color-text-subtle\)\}/);
});

test("a question outranks the pause; with no phase the chat is at rest", () => {
  assert.equal(api.stateOf("paused", true).kind, "ask");
  const rest = api.stateOf("", false);
  assert.equal(rest.kind, "idle");
  assert.equal(api.outlineOf(rest.kind), "");
});
