import { test } from "node:test";
import assert from "node:assert/strict";
import { readAll, readBytes } from "../src/bundles/files/file_bridge.js";
import { pagePicture } from "../src/bundles/files/page_picture.js";
import { FakeBridge } from "./fake_bridge.js";
import { SlowLine, bytesOver, numbered } from "./slow_line.js";

// FILES LEAVE ROOM ON THE PAGE'S ONE SOCKET (#1521): pictures, PDFs and long texts over a line of a fixed speed
// (`slow_line.js`), and how long another call waits behind them.

const MB = 1e6;
const PDF_MAX = 32 * 1024 * 1024;
const same = (a, b) => Buffer.compare(a, b) === 0;

for (const { speed, waits, takes } of [
  { speed: 2, waits: 300, takes: 16000 },
  { speed: 100, waits: 50, takes: 1200 },
]) {
  test(`a 30 MB file over 100 ms and ${speed} MB/s: another call waits at most ${waits} ms, and the file is here whole in ${takes} ms`, async (t) => {
    const line = new SlowLine(t, { rtt: 100, speed });
    const file = numbered(30 * MB);
    const { result, took, waited } = await line.run(readBytes(bytesOver(line, { "a.pdf": file }), "a.pdf", PDF_MAX));
    assert.ok(result.ok && same(result.bytes, file), "whole and in order");
    t.diagnostic(`another call waited ${waited} ms, the file took ${took} ms`);
    assert.ok(waited <= waits && took <= takes, `another call waited ${waited} ms, the file took ${took} ms`);
  });
}

test("a card of 8 pictures beside a 30 MB file over 2 MB/s: they share one line, the pictures do not wait for the file, and another call waits at most 300 ms", async (t) => {
  const line = new SlowLine(t, { rtt: 100, speed: 2 });
  const files = { "a.pdf": numbered(30 * MB) };
  for (let i = 0; i < 8; i++) files[`p/${i}.png`] = numbered(1.5 * MB + i);
  const bridge = bytesOver(line, files);
  const shown = [];
  const picture = pagePicture({
    view: async () => "v",
    call: (_, p) => bridge.call(p),
    url: (bytes) => (shown.push(bytes), `blob:${shown.length}`),
    revoke: () => {},
    on: () => () => {},
    onReconnect: () => () => {},
    gone: () => false,
  });
  let cardAt = 0;
  const card = Promise.all(Object.keys(files).slice(1).map(picture)).then(() => (cardAt = line.now));
  const { result, took, waited } = await line.run(Promise.all([readBytes(bridge, "a.pdf", PDF_MAX), card]));
  assert.ok(same(result[0].bytes, files["a.pdf"]));
  for (let i = 0; i < 8; i++) assert.ok(shown.some((b) => same(b, files[`p/${i}.png`])), `picture ${i} whole and in order`);
  t.diagnostic(`another call waited ${waited} ms, the card was here after ${Math.round(cardAt)} ms, all after ${took} ms`);
  assert.ok(waited <= 300 && took <= 22500, `another call waited ${waited} ms, all took ${took} ms`);
  assert.ok(cardAt <= 15000, `the pictures were here after ${Math.round(cardAt)} ms of ${took}`);
});

test("a text of very wide lines comes in pages of a piece's size: another call waits at most 200 ms over 2 MB/s", async (t) => {
  const line = new SlowLine(t, { rtt: 100, speed: 2 });
  const b = new FakeBridge();
  const text = Array.from({ length: 2000 }, (_, i) => `${i} `.padEnd(499, "x")).join("\n") + "\n";
  b.put("wide.txt", text);
  const over = { call: (p) => line.call(() => b.call(p), (r) => JSON.stringify(r).length) };
  const { result, waited } = await line.run(readAll(over, "wide.txt"));
  assert.ok(result.ok && result.text === text);
  t.diagnostic(`another call waited ${waited} ms`);
  assert.ok(waited <= 200, `another call waited ${waited} ms`);
});

test("a read given up sends nothing more: a picture's and a text's", async (t) => {
  const line = new SlowLine(t, { rtt: 100, speed: 2 });
  const bridge = bytesOver(line, { "a.pdf": numbered(30 * MB) });
  let wanted = true;
  const read = readBytes(bridge, "a.pdf", PDF_MAX, { still: () => wanted });
  await line.drain(() => bridge.calls.length >= 20);
  wanted = false;
  const sent = bridge.calls.length;
  await line.drain();
  assert.equal(bridge.calls.length, sent, "nothing was asked for after it was given up");
  assert.deepEqual([(await read).ok, (await read).refusal.reason], [false, "overtaken"]);

  const b = new FakeBridge();
  b.put("long.txt", "line\n".repeat(20000));
  let pages = 0;
  const text = await readAll({ call: (p) => (pages++, b.call(p)) }, "long.txt", { still: () => pages < 3 });
  assert.deepEqual([pages, text.ok, text.refusal.reason], [3, false, "overtaken"]);
});

test("a read that was refused in the middle asks for no more, and leaves the line to the others", async (t) => {
  const line = new SlowLine(t, { rtt: 100, speed: 2 });
  const files = { "a.pdf": numbered(30 * MB), "b.png": numbered(1.5 * MB) };
  const bridge = bytesOver(line, files);
  const read = readBytes(bridge, "a.pdf", PDF_MAX);
  await line.drain(() => bridge.calls.length >= 20);
  delete files["a.pdf"];
  const other = readBytes(bridge, "b.png", PDF_MAX);
  const { result } = await line.run(Promise.all([read, other]));
  assert.deepEqual([result[0].ok, result[0].refusal.reason], [false, "not_found"]);
  assert.ok(same(result[1].bytes, files["b.png"]));
  assert.ok(bridge.calls.filter((c) => c.path === "a.pdf").length < 60);
});

test("a call that throws fails its read, asks for no more of it, and the next read goes as ever", async (t) => {
  const line = new SlowLine(t, { rtt: 100, speed: 2 });
  const file = numbered(3 * MB);
  const bridge = bytesOver(line, { "a.pdf": file });
  let n = 0;
  const torn = { call: async (p) => (++n === 6 ? Promise.reject(new Error("torn")) : bridge.call(p)) };
  const read = readBytes(torn, "a.pdf", PDF_MAX).then(() => "read", (e) => e.message);
  await line.drain();
  assert.equal(await read, "torn");
  assert.ok(n <= 10, `${n} pieces were asked for`);
  const { result } = await line.run(readBytes(bridge, "a.pdf", PDF_MAX));
  assert.ok(same(result.bytes, file));
});
