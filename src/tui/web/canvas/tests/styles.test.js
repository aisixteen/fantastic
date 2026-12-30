import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { CANVAS_CSS } from "../src/bundles/canvas/styles.js";
import { markdownCss } from "../src/bundles/markdown/styles.js";
import { TERM_CSS } from "../src/bundles/terminal_view/terminal_view.js";

// desktop hides the chrome off hover; a minimized cell is its bar alone, so the
// bar must show regardless or the cell vanishes (owner 2026-10-12)
test("a cell's head always shows; its buttons show under the pointer, for the chosen cell and for the keyboard (#1366)", () => {
  const css = CANVAS_CSS.replace(/\s+/g, " ");
  for (const [, head] of css.matchAll(/ \.frame-head \{([^}]*)\}/g)) assert.doesNotMatch(head, /opacity: 0|pointer-events: none/);
  for (const at of [":hover", ".chosen", ":focus-within"]) assert.ok(css.includes(`.agent-frame${at} > .frame-head .actions`), at);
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

// A PERSON WHO ASKED FOR LESS MOTION sees none: every style that moves turns it off, for `::before` and `::after` too
// (`*` alone matches neither: a call's running dots went on)
test("every view that moves stands still under prefers-reduced-motion, pseudo-elements and transitions too", () => {
  const files = (dir) => readdirSync(dir).flatMap((n) => {
    const at = new URL(n, dir);
    return statSync(at).isDirectory() ? (n === "vendor" ? [] : files(new URL(`${n}/`, dir))) : n.endsWith(".js") ? [at] : [];
  });
  const crates = [new URL("../../../../lib/rust/crates/bundles/", import.meta.url), new URL("../../../bundles/", import.meta.url)];
  const views = crates.flatMap((d) => readdirSync(d).map((c) => new URL(`${c}/src/`, d)).filter((u) => statSync(u, { throwIfNoEntry: false })?.isDirectory())).flatMap((u) => files(u).filter((f) => f.pathname.endsWith("renderer.js")));
  const all = [...files(new URL("../src/", import.meta.url)), ...views];
  // the popup's style is in the page's head, with the canvas's; the faces' is a part of the canvas's and the dock's
  const moving = all.filter((f) => /\b(?:animation|transition)\s*:\s*[^;"]*(?:ms\b|\ds\b|\$\{)/.test(readFileSync(f, "utf8")) && !/\/(action_popup|face)\.js$/.test(f.pathname));
  const names = moving.map((f) => f.pathname.split("/").slice(-2).join("/")).sort();
  assert.deepEqual(names, ["canvas/styles.js", "preview/styles.js", "src/agents_renderer.js", "src/chat_renderer.js", "src/kernels_renderer.js"]);
  for (const f of moving) {
    const css = readFileSync(f, "utf8").replace(/\s+/g, "");
    assert.match(css, /@media\(prefers-reduced-motion:reduce\)\{\*,\*::before,\*::after[^{]*\{animation:none!important;transition:none!important;?\}/, f.pathname);
  }
});

// a row that comes in from below reaches under its place: past the dialog's bottom padding the conversation would be
// higher for that moment, and the view would follow an end that goes away again
test("in a chat, what comes in from below stays within the dialog's bottom padding, and only transform and opacity move", () => {
  const src = readFileSync(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js", import.meta.url), "utf8");
  const room = Number(/\.dialog\{[^}]*padding:16px var\(--pad\) (\d+)px/.exec(src)[1]);
  const frames = [...src.matchAll(/^@keyframes (m-[a-z]+)\{(.*)\}$/gm)];
  assert.equal(frames.length, 10);
  for (const [, name, body] of frames) {
    for (const [, prop] of body.matchAll(/[{;]([a-z-]+):/g)) assert.ok(["transform", "opacity"].includes(prop), `${name} moves ${prop}`);
    // a queued message is under the dialog, not in it
    if (name === "m-sent") continue;
    for (const [, y] of body.matchAll(/translateY\((-?\d+)px\)/g)) assert.ok(Number(y) < room, `${name}: ${y}px`);
  }
});
