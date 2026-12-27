import { test } from "node:test";
import assert from "node:assert/strict";
import { PICTURE_MAX, isPicture, pagePicture } from "../src/bundles/files/page_picture.js";

// A SMALL PICTURE OF A FILE (#1374): `ctx.page.picture`, over a fake folder view.

/** A fake page: folder views by folder (`views`: {dir: id | null}), files by path (`files`: bytes); every step is recorded. */
function page(views, files) {
  const log = [];
  const picture = pagePicture({
    view: async (dir) => {
      log.push(`view ${dir}`);
      return views[dir] ?? null;
    },
    call: async (id, p) => {
      log.push(`${id} ${p.type} ${p.path} ${p.offset}`);
      const bytes = files[p.path];
      if (bytes === undefined) return { error: "no such file", reason: "not_found" };
      return { bytes: bytes.subarray(p.offset, p.offset + p.length), size: bytes.length, eof: p.offset + p.length >= bytes.length, next_offset: p.offset + p.length };
    },
    url: (bytes, type) => `blob:${type}:${bytes.length}`,
    revoke: (url) => void log.push(`revoke ${url}`),
  });
  return { picture, log };
}

test("a picture is read whole through the folder view of its folder; free lets its bytes go, once", async () => {
  const { picture, log } = page({ plots: "v1", "": "v0" }, { "plots/a.png": new Uint8Array(5), "b.svg": new Uint8Array(3) });
  const a = await picture("plots/a.png");
  const b = await picture("b.svg");
  assert.deepEqual([a.url, b.url], ["blob:image/png:5", "blob:image/svg+xml:3"]);
  assert.deepEqual(log, ["view plots", "v1 read_stream plots/a.png 0", "view ", "v0 read_stream b.svg 0"]);
  a.free();
  a.free();
  assert.deepEqual(log.slice(4), ["revoke blob:image/png:5"]);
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
