import { test } from "node:test";
import assert from "node:assert/strict";
import { PATH_MAX, codePaths, foundPaths, pathShape } from "../src/bundles/markdown/found_paths.js";

// FILE PATHS IN A TEXT (#1374): what is found, with its line, and what is not.

const paths = (text) => foundPaths(text).map((f) => f.path);
const written = (text) => foundPaths(text).map((f) => text.slice(f.start, f.end));

test("a full path is found in plain text, with what was written around it left out", () => {
  assert.deepEqual(paths("Done. The plot is /work/plots/loss.png and that is all."), ["/work/plots/loss.png"]);
  assert.deepEqual(paths("/work/a/b"), ["/work/a/b"]);
  assert.deepEqual(paths("see (/work/a/b.txt), [/work/c/d.txt] and </work/e/f.txt>"), ["/work/a/b.txt", "/work/c/d.txt", "/work/e/f.txt"]);
  assert.deepEqual(paths("out=/work/out/x.csv"), ["/work/out/x.csv"]);
});

test("sentence punctuation after a path is not a part of it", () => {
  assert.deepEqual(paths("It is /work/a/b.png. Then /work/c/d.png, /work/e/f.png; and /work/g/h.png!"), ["/work/a/b.png", "/work/c/d.png", "/work/e/f.png", "/work/g/h.png"]);
  assert.deepEqual(written("Is it /work/a/b.png?"), ["/work/a/b.png"]);
});

test("a quoted path with spaces is one path, in double and in single quotes", () => {
  assert.deepEqual(paths('open "/work/my plots/final run.png" now'), ["/work/my plots/final run.png"]);
  assert.deepEqual(paths("open '/work/my plots/final run.png' now"), ["/work/my plots/final run.png"]);
  assert.deepEqual(written('open "/work/my plots/final run.png" now'), ["/work/my plots/final run.png"]);
  assert.deepEqual(paths('a "my plots/final run.png" b'), ["my plots/final run.png"]);
  // without quotes a path ends at the first space
  assert.deepEqual(paths("open /work/my plots/final run.png now"), ["/work/my"]);
  // a quote that does not close on its line holds no path with spaces
  assert.deepEqual(paths('he said "/work/a b\n/work/c/d.txt'), ["/work/a", "/work/c/d.txt"]);
});

test("a line, and a column, after a path are read and are not a part of the path", () => {
  assert.deepEqual(foundPaths("Traceback: /work/src/run.py:42"), [{ start: 11, end: 30, path: "/work/src/run.py", line: 42 }]);
  assert.deepEqual(foundPaths("src/run.py:42:7"), [{ start: 0, end: 15, path: "src/run.py", line: 42, col: 7 }]);
  assert.deepEqual(foundPaths("at /work/src/run.py:42."), [{ start: 3, end: 22, path: "/work/src/run.py", line: 42 }]);
});

test("a relative path needs a folder part and an extension, a leading ./ or a last slash", () => {
  assert.deepEqual(paths("see plots/a.png and ./notes.md and the folder plots/out/ too"), ["plots/a.png", "./notes.md", "plots/out"]);
  assert.deepEqual(paths("a.png alone, or notes, is no path"), []);
  assert.deepEqual(paths("src/lib/deep/mod.rs"), ["src/lib/deep/mod.rs"]);
});

test("a web address, a part of a word, a fraction and a lone slash are not found", () => {
  assert.deepEqual(paths("https://example.org/a/b.png and http://x.y/z/w.txt"), []);
  assert.deepEqual(paths("and/or, 1/2, km/h, 3/4.5, a / b, /, /word, //x/y, ../up/a.txt, /work/../etc/passwd"), []);
  assert.deepEqual(paths("C:\\work\\a.txt and a\\b/c.txt"), []);
  assert.deepEqual(paths("~/notes/a.txt"), []);
});

test("found paths do not overlap, and are in the order of the text", () => {
  const text = "f(/work/a/b.png) then plots/a.png then '/work/c d/e.png'";
  const got = foundPaths(text);
  assert.deepEqual(got.map((f) => f.path), ["/work/a/b.png", "plots/a.png", "/work/c d/e.png"]);
  for (let i = 1; i < got.length; i++) assert.ok(got[i].start >= got[i - 1].end);
});

test("a code span is one path when the whole of it is one, spaces and all", () => {
  assert.deepEqual(codePaths("/work/my plots/final run.png"), [{ start: 0, end: 28, path: "/work/my plots/final run.png" }]);
  assert.deepEqual(codePaths("/work/src/run.py:42"), [{ start: 0, end: 19, path: "/work/src/run.py", line: 42 }]);
  assert.deepEqual(codePaths("cat /work/a/b.txt").map((f) => f.path), ["/work/a/b.txt"]);
  assert.deepEqual(codePaths("npm run build"), []);
});

test("the shape of a path", () => {
  assert.equal(pathShape("/work/out/"), "/work/out");
  assert.equal(pathShape("/a"), null);
  assert.equal(pathShape(`/a/${"x".repeat(PATH_MAX)}`), null);
  assert.equal(pathShape("my plots/a.png"), null);
  assert.equal(pathShape("my plots/a.png", true), "my plots/a.png");
});

test("ten thousand paths are found in one pass: the characters looked at stay within a few times the text", () => {
  const text = Array.from({ length: 10000 }, (_, i) => `/work/plots/p${i}.png`).join(" ");
  const meter = { steps: 0 };
  assert.equal(foundPaths(text, meter).length, 10000);
  assert.ok(meter.steps <= 3 * text.length, `${meter.steps} steps for ${text.length} characters`);
  // the worst cases: openers with no path, and quotes that never close
  for (const worst of ["=a".repeat(50000), '"'.repeat(50000), `"${"a ".repeat(50000)}`, "(".repeat(100000)]) {
    const m = { steps: 0 };
    foundPaths(worst, m);
    assert.ok(m.steps <= 4 * worst.length, `${m.steps} steps for ${worst.length} characters`);
  }
});
