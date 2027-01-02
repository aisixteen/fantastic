import { test } from "node:test";
import assert from "node:assert/strict";
import { KEPT_PICTURES, PICTURE_MAX, isPicture, pagePicture } from "../src/bundles/files/page_picture.js";

// A SMALL PICTURE OF A FILE (#1374): `ctx.page.picture`, over a fake folder view.

/** A fake page: folder views by folder (`views`: {dir: id | null}), files by path (`files`: bytes); every step is recorded. */
function page(views, files, { watches = true } = {}) {
  const log = [];
  const watched = [];
  const heard = new Map();
  const back = new Set();
  const gone = new Set();
  const picture = pagePicture({
    view: async (dir) => {
      log.push(`view ${dir}`);
      return views[dir] ?? null;
    },
    on: (id, fn) => (heard.set(id, fn), () => heard.delete(id)),
    onReconnect: (fn) => (back.add(fn), () => back.delete(fn)),
    gone: (id) => gone.has(id),
    call: async (id, p) => {
      if (p.type !== "read_stream") {
        watched.push(`${p.type} ${p.path}`);
        return watches ? { ok: true } : { error: "no watch", reason: "watch_failed" };
      }
      log.push(`${id} ${p.type} ${p.path} ${p.offset}`);
      const bytes = files[p.path];
      if (bytes === undefined) return { error: "no such file", reason: "not_found" };
      return { bytes: bytes.subarray(p.offset, p.offset + p.length), size: bytes.length, eof: p.offset + p.length >= bytes.length, next_offset: p.offset + p.length };
    },
    url: (bytes, type) => `blob:${type}:${bytes.length}`,
    revoke: (url) => void log.push(`revoke ${url}`),
  });
  const changed = async (id, path) => {
    heard.get(id)?.({ type: "changed", path, kind: "modified" });
    await new Promise((r) => setTimeout(r, 0));
  };
  return { picture, log, watched, changed, gone, reconnect: () => [...back].forEach((fn) => fn()) };
}
const reads = (log) => log.filter((l) => l.includes("read_stream")).length;

test("a picture is read whole through the folder view of its folder; free lets its bytes go, once", async () => {
  const { picture, log } = page({ plots: "v1", "": "v0" }, { "plots/a.png": new Uint8Array(5), "b.svg": new Uint8Array(3) });
  const a = await picture("plots/a.png");
  const b = await picture("b.svg");
  assert.deepEqual([a.url, b.url], ["blob:image/png:5", "blob:image/svg+xml:3"]);
  assert.deepEqual(log, ["view plots", "v1 read_stream plots/a.png 0", "view ", "v0 read_stream b.svg 0"]);
});

test("a picture read once is not read again while its file is unchanged; a change reads it anew and lets the old bytes go once nobody shows them", async () => {
  const files = { "plots/a.png": new Uint8Array(5) };
  const { picture, log, watched, changed } = page({ plots: "v1" }, files);
  const first = await picture("plots/a.png");
  first.free();
  first.free();
  const again = await picture("plots/a.png");
  assert.equal(again.url, first.url);
  assert.equal(reads(log), 1);
  assert.deepEqual(watched, ["watch_path plots/a.png"]);
  files["plots/a.png"] = new Uint8Array(6);
  await changed("v1", "plots/a.png");
  assert.ok(!log.some((l) => l.startsWith("revoke")), "it is still shown");
  const anew = await picture("plots/a.png");
  assert.equal(anew.url, "blob:image/png:6");
  assert.equal(reads(log), 2);
  again.free();
  assert.deepEqual(log.filter((l) => l.startsWith("revoke")), ["revoke blob:image/png:5"]);
});

test("a file changed while it is read is shown and not kept; so is one that cannot be watched", async () => {
  const w = page({ plots: "v1" }, { "plots/a.png": new Uint8Array(5) });
  const p = w.picture("plots/a.png");
  while (reads(w.log) === 0) await new Promise((r) => setImmediate(r));
  w.changed("v1", "plots/a.png");
  (await p).free();
  await w.picture("plots/a.png");
  const n = page({ plots: "v1" }, { "plots/a.png": new Uint8Array(5) }, { watches: false });
  (await n.picture("plots/a.png")).free();
  assert.deepEqual(n.log.filter((l) => l.startsWith("revoke")), ["revoke blob:image/png:5"]);
  await n.picture("plots/a.png");
  assert.equal(reads(n.log), 2);
});

test("after the page's socket came back every picture is read anew", async () => {
  const w = page({ plots: "v1" }, { "plots/a.png": new Uint8Array(5) });
  (await w.picture("plots/a.png")).free();
  w.reconnect();
  await new Promise((r) => setTimeout(r, 5));
  await w.picture("plots/a.png");
  assert.equal(reads(w.log), 2);
});

test("a picture whose folder view was deleted is read anew, through another view", async () => {
  const views = { plots: "v1" };
  const files = { "plots/a.png": new Uint8Array(5) };
  const { picture, log, gone } = page(views, files);
  (await picture("plots/a.png")).free();
  gone.add("v1");
  views["plots"] = "v2";
  files["plots/a.png"] = new Uint8Array(9);
  assert.equal((await picture("plots/a.png")).url, "blob:image/png:9");
  assert.equal(log.at(-1), "v2 read_stream plots/a.png 0");
});

test("two pictures of a folder whose view was deleted share its one new view", async () => {
  const views = { plots: "v1" };
  const files = { "plots/a.png": new Uint8Array(5), "plots/b.png": new Uint8Array(6) };
  const { picture, log, gone } = page(views, files);
  for (const path of Object.keys(files)) (await picture(path)).free();
  gone.add("v1");
  views["plots"] = "v2";
  await Promise.all(Object.keys(files).map((path) => picture(path)));
  assert.deepEqual(log.filter((l) => l.startsWith("view ")), ["view plots", "view plots"]);
});

test("the page keeps so many pictures: the one asked for longest ago goes, and its watch with it", async () => {
  const files = Object.fromEntries(Array.from({ length: KEPT_PICTURES + 1 }, (_, n) => [`p/${n}.png`, new Uint8Array(1)]));
  const w = page({ p: "v1" }, files);
  for (const path of Object.keys(files)) (await w.picture(path)).free();
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(w.watched.filter((l) => l.startsWith("unwatch")), ["unwatch_path p/0.png"]);
  const was = reads(w.log);
  await w.picture("p/5.png");
  assert.equal(reads(w.log), was);
  await w.picture("p/0.png");
  assert.equal(reads(w.log), was + 1);
});

test("several pictures of one folder ask for its view once, also while it is on the way", async () => {
  const { picture, log } = page({ plots: "v1" }, { "plots/a.png": new Uint8Array(1), "plots/b.png": new Uint8Array(2) });
  const got = await Promise.all([picture("plots/a.png"), picture("plots/b.png")]);
  await picture("plots/a.png");
  assert.deepEqual(got.map((g) => g.url), ["blob:image/png:1", "blob:image/png:2"]);
  assert.equal(log.filter((l) => l.startsWith("view")).length, 1);
});

test("no picture: another type, a PDF, a file over the bound, one that is not there, a folder with no view", async () => {
  const { picture, log } = page({ plots: "v1" }, { "plots/big.png": new Uint8Array(PICTURE_MAX + 1), "plots/a.pdf": new Uint8Array(1), "plots/a.txt": new Uint8Array(1), "x/a.png": new Uint8Array(1) });
  assert.equal(await picture("plots/a.txt"), null);
  assert.equal(await picture("plots/a.pdf"), null);
  assert.deepEqual(log, [], "nothing was asked for a file that is no picture");
  assert.equal(await picture("plots/big.png"), null);
  assert.equal(log.filter((l) => l.includes("read_stream")).length, 1, "a file over the bound is refused at its first chunk");
  assert.equal(await picture("plots/gone.png"), null);
  assert.equal(await picture("x/a.png"), null);
  assert.equal(await picture(7), null);
  // a read that was refused asks for the folder's view again the next time (it may be gone)
  assert.equal(log.filter((l) => l === "view plots").length, 2);
  assert.ok(!log.some((l) => l.startsWith("revoke")));
});

test("a picture for a card: a picture type of at most the bound; a PDF and other files are none", () => {
  assert.deepEqual(
    [isPicture("a.png", 10), isPicture("a.PNG", PICTURE_MAX), isPicture("a.png", PICTURE_MAX + 1), isPicture("a.pdf", 10), isPicture("a.md", 10), isPicture("png", 10)],
    [true, true, false, false, false, false],
  );
});
