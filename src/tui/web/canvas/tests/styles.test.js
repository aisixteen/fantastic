import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { CANVAS_CSS } from "../src/bundles/canvas/styles.js";
import { markdownCss } from "../src/bundles/markdown/styles.js";
import { TERM_CSS } from "../src/bundles/terminal_view/terminal_view.js";

// desktop hides the chrome off hover; a minimized cell is its bar alone, so the
// bar must show regardless or the cell vanishes (owner 2026-10-12)
test("a minimized cell's head bar and bezel show without hover", () => {
  const css = CANVAS_CSS.replace(/\s+/g, " ");
  assert.match(css, /\.agent-frame\.minimized > \.frame-head \{ opacity: 1 !important; pointer-events: auto !important; \}/);
  assert.match(css, /\.agent-frame\.minimized::before \{ opacity: 1 !important; \}/);
});

test("a minimized cell hides its body, not unmounts it", () => {
  const css = CANVAS_CSS.replace(/\s+/g, " ");
  assert.match(css, /\.agent-frame\.minimized > \.frame-body,[^{]*\{ visibility: hidden;/);
});

test("a stopped terminal's overlay covers the cell; its ▶ buttons take clicks (in the frame's shadow root)", () => {
  const css = TERM_CSS.replace(/\s+/g, " ");
  assert.match(css, /\.term-stopped \{ position: absolute; inset: 0;/);
  assert.match(css, /\.term-stopped\[hidden\] \{ display: none; \}/);
  assert.match(css, /\.term-stopped button \{[^}]*cursor: pointer;/);
});

/** The one-line rules of `css`: selector → its declarations; one written twice (in a media query too) holds both. */
function rulesOf(css) {
  const out = Object.create(null);
  for (const [, selector, body] of css.matchAll(/^\s*([^{}@\n]+?)\s*\{([^{}\n]*)\}\s*$/gm)) {
    const own = (out[selector] ??= {});
    for (const d of body.split(";")) {
      const at = d.indexOf(":");
      if (at > 0) own[d.slice(0, at).trim()] = d.slice(at + 1).trim();
    }
  }
  return out;
}

// #1001: a run of 2,000 characters with no break point (a path, a line of `═`, JSON with no space) in a chat's
// row. The drawn widths are the browser e2e's (E281); these are the rules that keep them.
test("in a chat, every kind of row breaks an unbroken run, and a bubble is never wider than its column (#1001)", () => {
  const src = readFileSync(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js", import.meta.url), "utf8");
  const chat = rulesOf(src);
  // a bubble, the live status, a notice, a thought, a call's title, its reply, a question
  for (const kind of [".msg", ".live-status", ".notice", ".think .body", ".call", ".call pre", ".inq .q"]) {
    const r = chat[kind];
    assert.ok(r, `${kind}: no rule of that name`);
    assert.ok(r["overflow-wrap"] === "anywhere" || r["word-break"] === "break-all", `${kind} does not break an unbroken run: ${JSON.stringify(r)}`);
  }
  // `min-width: 0`: a flex child takes its column's width, not its longest word's
  assert.deepEqual([chat[".who"]["max-width"], chat[".who"]["min-width"]], ["85%", "0"]);
  assert.deepEqual([chat[".msg"]["max-width"], chat[".msg"]["min-width"], chat[".msg"]["box-sizing"]], ["100%", "0", "border-box"]);
});

test("in a chat's bubble a code block keeps its lines and scrolls sideways inside it (#1001)", () => {
  const md = rulesOf(markdownCss());
  assert.deepEqual([md[".md pre"]["max-width"], md[".md pre"]["overflow-x"]], ["100%", "auto"]);
  assert.equal(md[".md pre code"]["white-space"], "pre", "its lines are not wrapped");
});
