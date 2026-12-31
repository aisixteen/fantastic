import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";

// A PAUSED CHAT (#219) in the agent list: its published phase `paused` draws the II badge on the
// muted colours and a greyed face; a resume with nothing held leaves it at rest.

const src = readFileSync(fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url)), "utf8");

test("paused: the II badge, the word paused", () => {
  const s = api.stateOf("paused", false);
  assert.deepEqual({ ...s }, { kind: "paused", label: "paused", glyph: "II" });
});

test("paused is drawn muted: the badge on text-subtle, the face grey", () => {
  assert.match(src, /\.badge\.paused\{display:grid;background:var\(--fc-color-text-subtle\);color:var\(--fc-color-accent-on\)\}/);
  assert.match(src, /\.gl\.paused>\.face\{filter:grayscale\(1\) opacity\(\.6\)\}/);
});

test("a question outranks the pause; with no phase the chat is at rest", () => {
  assert.equal(api.stateOf("paused", true).kind, "ask");
  const rest = api.stateOf("", false);
  assert.equal(rest.kind, "idle");
});
