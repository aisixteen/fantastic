import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// THE RULE (#923): a renderer's logic is a pure state module (inputs in, display state out) and
// the DOM code only binds to it. Two checks keep it:
// - a state module names no DOM: no `document`, no element, no listener, no class or style;
// - a DOM binder's decision points (`if`, `?:`, `&&`, `||`, `??`, `switch`, `case`) are counted
//   and held to a budget: logic added beside the DOM fails here, and the review sees the budget
//   raised; logic moved out lowers it (the test asks for the lower number).

const src = (path) => readFileSync(new URL(`../src/${path}`, import.meta.url), "utf8");

/** The code with its comments and string bodies blanked (a word in a comment or a title is not code). */
function codeOf(text) {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    const n = text[i + 1];
    if (c === "/" && n === "/") {
      while (i < text.length && text[i] !== "\n") i++;
    } else if (c === "/" && n === "*") {
      const end = text.indexOf("*/", i + 2);
      i = end < 0 ? text.length : end + 2;
    } else if (c === '"' || c === "'" || c === "`") {
      out += c;
      i++;
      while (i < text.length && text[i] !== c) {
        if (text[i] === "\\") i++;
        else if (c === "`" && text[i] === "$" && text[i + 1] === "{") {
          // a template's `${…}` is code: keep it
          let depth = 0;
          for (; i < text.length; i++) {
            if (text[i] === "{") depth++;
            else if (text[i] === "}" && --depth === 0) break;
            out += text[i];
          }
        }
        i++;
      }
      out += c;
      i++;
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

const DOM = /\b(document|window|HTMLElement|HTMLInputElement|Element|Node|addEventListener|innerHTML|textContent|classList|querySelector(All)?|dataset|setAttribute|style|closest)\b/g;

/** The DOM names a state module's code uses. */
const domNames = (text) => [...new Set([...codeOf(text).matchAll(DOM)].map((m) => m[1]))].sort();

/** A file's decision points: `if (`, `switch (`, `case `, a ternary `?`, `&&`, `||`, `??`. */
function decisions(text) {
  const code = codeOf(text);
  const words = code.match(/\b(if|switch|case)\b/g)?.length ?? 0;
  const ops = code.match(/&&|\|\||\?\?|\?(?![.?:])/g)?.length ?? 0;
  return words + ops;
}

/** The state modules: pure, no DOM. */
const STATE = [
  "bundles/canvas/canvas_state.js",
  "bundles/canvas/view_mode.js",
  "bundles/canvas/layout.js",
  "bundles/canvas/dock.js",
  "bundles/canvas/dock_state.js",
  "bundles/files/tree_model.js",
  "bundles/files/tree_view.js",
  "bundles/files/tree_vm.js",
  "bundles/files/files_vm.js",
  "bundles/preview/preview_vm.js",
  "bundles/files/watch_ledger.js",
  "bundles/files/transfers.js",
  "bundles/files/paths.js",
  "bundles/files/drag.js",
  "bundles/files/tree_marks.js",
  "bundles/preview/preview_model.js",
  "bundles/preview/header_model.js",
  "bundles/terminal_view/turns.js",
  "bundles/robot/moods.js",
  "bundles/robot/rig.js",
  "bundles/robot/skins.js",
];

/** The DOM binders of the canvas and the file tree, and their budget of decision points. */
const BUDGET = {
  "bundles/files/tree_panel.js": 26,
  "bundles/canvas/canvas.js": 89,
  "bundles/canvas/dock_page.js": 8,
  "bundles/canvas/dock_view.js": 24,
  "bundles/canvas/dock_dnd.js": 4,
};

test("the scan reads code, not comments or strings: a DOM word in either is not code", () => {
  assert.deepEqual(domNames(`// document.body\nconst a = "the window"; /* classList */`), []);
  assert.deepEqual(domNames("const t = `x ${el.textContent} y`;"), ["textContent"]);
  assert.deepEqual(domNames(`const li = document.createElement("li"); li.classList.add("x");`), ["classList", "document"]);
});

test("the count of decision points sees each kind once, and none in comments, strings or `?.`", () => {
  assert.equal(decisions(`if (a) b(); // if (c)\nconst s = "a && b ? c : d";`), 1);
  assert.equal(decisions("const v = a ? b : c; const w = x?.y ?? z; switch (k) { case 1: }"), 4);
  assert.equal(decisions("ok = a && b || c;"), 2);
  assert.equal(decisions("const t = `${a ? 'x' : 'y'}`;"), 1);
  assert.equal(decisions("function f(o?: T, p?: U): void {}"), 0, "an optional parameter is not a ternary");
});

test("a state module names no DOM (#923)", () => {
  for (const f of STATE) assert.deepEqual(domNames(src(f)), [], `${f} touches the DOM: its logic belongs in a state module and its binding in the renderer`);
});

test("a state module with a DOM line in it fails the scan (the check's negative control)", () => {
  const bad = `${src("bundles/files/tree_view.js")}\nexport const paint = (li: HTMLElement): void => li.classList.add("x");\n`;
  assert.deepEqual(domNames(bad), ["HTMLElement", "classList"]);
});

test("a DOM binder keeps to its budget of decision points: new logic goes in its state module (#923)", () => {
  for (const [f, budget] of Object.entries(BUDGET)) {
    const n = decisions(src(f));
    assert.ok(n <= budget, `${f} has ${n} decision points, over its budget of ${budget}: move the new logic into its state module`);
    assert.equal(n, budget, `${f} has ${n} decision points, under its budget of ${budget}: lower the budget to ${n}`);
  }
});
