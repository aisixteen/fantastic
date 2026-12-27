import { test } from "node:test";
import assert from "node:assert/strict";
import { STAT_FOLDERS, pageStat, projectPath } from "../src/bundles/files/page_stat.js";

// IS A PATH THERE (#1374): `ctx.page.stat`, over a fake agents list.

/** A fake page: the list `agents` serves `/work` with `tree` ({folder: [entries]}); every call is recorded. */
function page(tree, o = {}) {
  const calls = [];
  const stat = pageStat({
    list: () => ("list" in o ? o.list : "agents"),
    reflect: async (id) => {
      calls.push(`reflect ${id}`);
      return o.reflect ?? { files_root: "/work", files_id: "files" };
    },
    call: async (id, p) => {
      calls.push(`${p.type} ${p.path}`);
      if (o.refuse) return { error: "refused", reason: "denied" };
      const files = tree[p.path];
      return files === undefined ? { error: "no such folder", reason: "not_found" } : { files };
    },
    filesId: async () => o.canvasFiles ?? "files",
  });
  return { stat, calls };
}
const file = (name, size = 10) => ({ name, path: name, type: "file", size });
const dir = (name) => ({ name, path: name, type: "dir" });

test("a path under the folder becomes its project path; one outside it is null and never asked for", async () => {
  const { stat, calls } = page({ plots: [file("a.png", 2048)], ".": [dir("plots"), file("notes.md")] });
  const got = await stat(["/work/plots/a.png", "/tmp/plots/a.png", "plots/a.png", "/work/notes.md", "./notes.md", "/work2/plots/a.png", "/work/../etc/passwd", "../x/a.png"]);
  assert.deepEqual(got, [
    { path: "plots/a.png", size: 2048, dir: false, picture: true },
    null,
    { path: "plots/a.png", size: 2048, dir: false, picture: true },
    { path: "notes.md", size: 10, dir: false, picture: false },
    { path: "notes.md", size: 10, dir: false, picture: false },
    null,
    null,
    null,
  ]);
  // `/tmp/plots/a.png` was not read as `tmp/plots/a.png`: only the two folders of the paths inside were listed
  assert.deepEqual(calls.filter((c) => c.startsWith("list")).sort(), ["list .", "list plots"]);
});

test("the project path of a written path", () => {
  assert.equal(projectPath("/work/a/b.txt", "/work"), "a/b.txt");
  assert.equal(projectPath("/work/a/b.txt", "/work/"), "a/b.txt");
  assert.equal(projectPath("/work", "/work"), "");
  assert.equal(projectPath("/workshop/a.txt", "/work"), null);
  assert.equal(projectPath("/tmp/x", "/work"), null);
  assert.equal(projectPath("a//b.txt", "/work"), "a/b.txt");
  assert.equal(projectPath("C:\\a\\b.txt", "/work"), null);
  assert.equal(projectPath("/a/b", ""), null);
});

test("a folder is answered as a folder, and the list's folder itself with no listing", async () => {
  const { stat, calls } = page({ ".": [dir("plots")], plots: [dir("out")] });
  assert.deepEqual(await stat(["/work/plots", "plots/out", "/work"]), [
    { path: "plots", size: 0, dir: true, picture: false },
    { path: "plots/out", size: 0, dir: true, picture: false },
    { path: "", size: 0, dir: true, picture: false },
  ]);
  assert.deepEqual(calls.filter((c) => c.startsWith("list")).sort(), ["list .", "list plots"]);
});

test("two hundred paths in one folder make one list, and the same path twice is asked once", async () => {
  const names = Array.from({ length: 200 }, (_, i) => `p${i}.png`);
  const { stat, calls } = page({ plots: names.map((n) => file(n)) });
  const got = await stat([...names.map((n) => `/work/plots/${n}`), "/work/plots/p0.png"]);
  assert.equal(got.filter((g) => g !== null).length, 201);
  assert.deepEqual(calls.filter((c) => c.startsWith("list")), ["list plots"]);
});

test("two calls at once share the folder's listing and the read of the list's folder", async () => {
  const { stat, calls } = page({ plots: [file("a.png")] });
  const [a, b] = await Promise.all([stat(["plots/a.png"]), stat(["/work/plots/a.png"])]);
  assert.deepEqual(a, b);
  assert.deepEqual(calls, ["reflect agents", "list plots"]);
  // nothing is kept once it answered: a later call asks again, so a file made meanwhile is found
  await stat(["plots/a.png"]);
  assert.deepEqual(calls, ["reflect agents", "list plots", "reflect agents", "list plots"]);
});

test("a file the listing does not name is null", async () => {
  const { stat } = page({ plots: [file("a.png")] });
  assert.deepEqual(await stat(["/work/plots/missing.png", "/work/nofolder/a.png"]), [null, null]);
});

test("a refused list, no list, a list with no file agent, and views of another file agent answer null for everything", async () => {
  const tree = { plots: [file("a.png")] };
  for (const o of [{ refuse: true }, { list: null }, { reflect: { files_root: "", files_id: "" } }, { reflect: { error: "denied" } }, { canvasFiles: "other_files" }]) {
    const { stat, calls } = page(tree, o);
    assert.deepEqual(await stat(["/work/plots/a.png", "plots/a.png"]), [null, null], JSON.stringify(o));
    if (!o.refuse) assert.deepEqual(calls.filter((c) => c.startsWith("list")), [], JSON.stringify(o));
  }
});

test("the folder past the bound of one call is not asked", async () => {
  const tree = {};
  for (let i = 0; i <= STAT_FOLDERS; i++) tree[`d${i}`] = [file("a.txt")];
  const { stat, calls } = page(tree);
  const got = await stat(Object.keys(tree).map((d) => `${d}/a.txt`));
  assert.equal(calls.filter((c) => c.startsWith("list")).length, STAT_FOLDERS);
  assert.equal(got.filter((g) => g !== null).length, STAT_FOLDERS);
  assert.equal(got[STAT_FOLDERS], null);
});

test("a list that is not ready yet is waited for: the paths are asked once it is, not answered null", async () => {
  let ready;
  const calls = [];
  const stat = pageStat({
    list: () => new Promise((r) => (ready = r)),
    reflect: async () => ({ files_root: "/work", files_id: "files" }),
    call: async (id, p) => (calls.push(`${id} ${p.type} ${p.path}`), { files: [file("a.md")] }),
    filesId: async () => "files",
  });
  let got = null;
  const asked = stat(["/work/a.md"]).then((r) => (got = r));
  await new Promise((r) => setImmediate(r));
  assert.deepEqual([got, calls], [null, []], "nothing is answered or asked before the list is ready");
  ready("agents");
  await asked;
  assert.deepEqual([got, calls], [[{ path: "a.md", size: 10, dir: false, picture: false }], ["agents list ."]]);
});
