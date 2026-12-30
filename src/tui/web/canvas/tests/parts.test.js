import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

// THE SEMANTIC IDS (#921): each file that draws a part the e2e driver reaches declares its
// `data-part` names in `PARTS`. A name it writes is declared (a keyed `name:<key>` by its
// `name:`), and a name it declares is written.

const FILES = [
  "../src/bundles/canvas/canvas.js",
  "../src/bundles/canvas/cell_frame.js",
  "../src/bundles/canvas/add_here.js",
  "../src/bundles/canvas/canvas_light.js",
  "../src/bundles/canvas/action_popup.js",
  "../src/bundles/canvas/cut_text.js",
  "../src/bundles/terminal_view/terminal_view.js",
  "../../../bundles/fantastic-agents/src/agents_renderer.js",
  "../../../bundles/fantastic-kernels/src/kernels_renderer.js",
  "../../../bundles/fantastic-sidebar/src/sidebar_renderer.js",
];

const read = (rel) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");

/** The names in the file's `PARTS = [...]`. */
export const declared = (src) => {
  const m = /PARTS = \[([^\]]*)\]/.exec(src);
  return m ? [...m[1].matchAll(/"([^"]+)"/g)].map((x) => x[1]) : [];
};

/** The literal names the file writes as a `data-part`: whole names and keyed `name:` heads (whole-line comments skipped). */
export const written = (text) => {
  const src = text.replace(/^\s*\/\/.*$/gm, "");
  const pats = [
    /data-part="([^"$]+)"/g,
    /setAttribute\("data-part",\s*"([^"]+)"\)/g,
    /dataset(?:\.part|\["part"\])\s*=\s*"([^"]+)"(?!\s*\+)/g,
    /dataset(?:\.part|\["part"\])\s*=\s*`([a-z-]+:)\$\{/g,
    /dataset(?:\.part|\["part"\])\s*=\s*"([a-z-]+:)"\s*\+/g,
  ];
  return pats.flatMap((p) => [...src.matchAll(p)].map((x) => x[1]));
};

const covers = (decl, name) => decl.includes(name) || decl.includes(name.slice(0, name.indexOf(":") + 1));

for (const rel of FILES) {
  const src = read(rel);
  const decl = declared(src);
  const out = written(src);
  test(`${rel}: every part it writes is declared`, () => {
    assert.ok(decl.length > 0, "no PARTS");
    assert.deepEqual(out.filter((n) => !covers(decl, n)), []);
  });
  test(`${rel}: every part it declares is written`, () => {
    assert.deepEqual(decl.filter((d) => !out.some((n) => n === d || (d.endsWith(":") && n.startsWith(d)))), []);
  });
}

test("the scan reads a declaration and the ways a part is written", () => {
  const src = '// data-part="said"\nvar PARTS = ["a", "k:"];\nx.dataset.part = "a"; y.dataset["part"] = `k:${z}`; w.dataset.part = "k:" + v;';
  assert.deepEqual(declared(src), ["a", "k:"]);
  assert.deepEqual(written(src), ["a", "k:", "k:"]);
  assert.ok(covers(["k:"], "k:se") && !covers(["k:"], "q"));
});
