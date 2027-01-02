import { test } from "node:test";
import assert from "node:assert/strict";
import { PreviewVM } from "../src/bundles/preview/preview_vm.js";
import { FilesVM } from "../src/bundles/files/files_vm.js";
import { WatchHub } from "../src/bundles/files/file_bridge.js";
import { FakeBridge, settle } from "./fake_bridge.js";
import { SlowLine } from "./slow_line.js";

// THE PREVIEWER'S VIEW-MODEL (#1100): what it is bound to (the tree's selection, or a pinned path),
// the file it loads and holds live, and the header, note and body models the view draws. No DOM.

function disk() {
  const b = new FakeBridge();
  b.put("a.txt", "one\ntwo\n");
  b.put("docs/readme.md", "# Title\n");
  b.put("pic.png", "x");
  b.put("docs/prd.pdf", "%PDF-1.1");
  b.put("a.zip", "z");
  b.mkdir("empty");
  return b;
}

function preview(b = disk(), state = {}) {
  const files = new FilesVM({});
  const saved = [];
  const vm = new PreviewVM({ bridge: b, hub: new WatchHub(b, b.subscribe), selfId: "pv1", persist: (s) => saved.push(s), files, state });
  return { vm, files, saved };
}

test("with no selection it shows nothing, and says so", async () => {
  const { vm } = preview();
  await settle();
  assert.deepEqual(vm.body.value, { k: "message", cls: "pv-empty", text: "Select a file or an agent in the tree." });
  assert.equal(vm.header.value.hidden, true);
  assert.equal(vm.header.value.title, "nothing selected");
  vm.dispose();
});

test("it follows the tree: a selected text file is read, held live, and drawn as text", async () => {
  const b = disk();
  const { vm, files, saved } = preview(b);
  files.select({ path: "a.txt", agent: null });
  await settle();
  assert.deepEqual(vm.body.value, { k: "text", text: "one\ntwo\n", name: "a.txt", big: false, warn: null });
  const h = vm.header.value;
  assert.equal(h.title, "a.txt");
  assert.equal(h.kind, "file");
  assert.equal(h.live, true);
  assert.equal(h.meta, "2 lines · 8 bytes · txt");
  assert.equal(h.pinned, false);
  assert.ok(b.watched.has("a.txt"));
  assert.deepEqual(saved[saved.length - 1], { follow: true, pinned: null, mode: "file", path: "a.txt" });
  b.put("a.txt", "one\ntwo\nthree\n");
  await settle();
  assert.equal(vm.body.value.text, "one\ntwo\nthree\n", "a change on disk shows");
  vm.dispose();
});

test("markdown is drawn rendered, or as its source with the Source chip", async () => {
  const { vm, files } = preview();
  files.select({ path: "docs/readme.md", agent: null });
  await settle();
  assert.equal(vm.body.value.k, "markdown");
  assert.equal(vm.body.value.dir, "docs");
  assert.deepEqual(vm.header.value.sourceChip, { active: false });
  vm.setSource(true);
  assert.equal(vm.body.value.k, "text");
  assert.equal(vm.body.value.text, "# Title\n");
  assert.deepEqual(vm.header.value.sourceChip, { active: true });
  vm.dispose();
});

test("a folder is a listing, folders first; an empty one says so; a binary is a card", async () => {
  const { vm, files } = preview();
  files.select({ path: "docs", agent: null });
  await settle();
  assert.deepEqual(vm.body.value, { k: "dir", rows: [{ name: "⋯ prd.pdf", size: "8 B" }, { name: "⋯ readme.md", size: "8 B" }] });
  assert.equal(vm.header.value.kind, "folder");
  files.select({ path: "empty", agent: null });
  await settle();
  assert.deepEqual(vm.body.value, { k: "message", cls: "pv-empty", text: "This folder is empty." });
  files.select({ path: "a.zip", agent: null });
  await settle();
  assert.deepEqual(vm.body.value, { k: "card", lines: ["a.zip", "zip · 1 B", "binary: no content is shown"] });
  vm.dispose();
});

const said = (b) => ({ ...b, bytes: new TextDecoder().decode(b.bytes) });

test("a picture and a PDF are drawn from their bytes, again when they change on disk; one over the cap is a card", async () => {
  const b = disk();
  const { vm, files } = preview(b);
  files.select({ path: "pic.png", agent: null });
  await settle();
  assert.deepEqual(said(vm.body.value), { k: "image", name: "pic.png", bytes: "x", mime: "image/png" });
  files.select({ path: "docs/prd.pdf", agent: null });
  await settle();
  assert.deepEqual(said(vm.body.value), { k: "pdf", name: "prd.pdf", bytes: "%PDF-1.1", mime: "application/pdf" });
  b.put("docs/prd.pdf", "%PDF-1.2");
  await settle();
  assert.equal(said(vm.body.value).bytes, "%PDF-1.2", "a change on disk shows");
  b.sizes.set("docs/prd.pdf", 64 * 1024 * 1024);
  await vm.refresh();
  assert.deepEqual(vm.body.value, { k: "card", lines: ["prd.pdf", "pdf · 64.0 MiB", "binary: no content is shown"] });
  vm.dispose();
});

test("a pinch zooms the picture shown; changed on disk it keeps the zoom, another file opens at its own size", async () => {
  const b = disk();
  const { vm, files } = preview(b);
  files.select({ path: "pic.png", agent: null });
  await settle();
  assert.deepEqual([vm.zoom, vm.zoomBy(2), vm.zoomBy(1.5)], [1, 2, 3]);
  b.put("pic.png", "y");
  await settle();
  assert.deepEqual([said(vm.body.value).bytes, vm.zoom], ["y", 3]);
  files.select({ path: "docs/prd.pdf", agent: null });
  await settle();
  assert.deepEqual([vm.zoom, vm.zoomBy(0.5)], [1, 0.5]);
  vm.dispose();
});

test("a file view that reaches only its own path draws its PDF: `read` refuses it as not text, its bytes come from `read_stream`", async () => {
  for (const no of [
    { error: "list: outside this view", reason: "unauthorized" },
    { error: "'v' holds no call 'list' on 'files'", reason: "not_allowed" },
  ]) {
    const b = disk();
    b.binary.add("docs/prd.pdf");
    const was = b.call.bind(b);
    b.call = async (p) => (p["type"] === "list" ? no : was(p));
    const { vm } = preview(b, { pinned: "docs/prd.pdf" });
    await settle();
    assert.deepEqual(said(vm.body.value), { k: "pdf", name: "prd.pdf", bytes: "%PDF-1.1", mime: "application/pdf" });
    assert.equal(vm.header.value.meta, "8 bytes · pdf");
    vm.dispose();
  }
});

test("a view with no `read_stream` line says the refusal", async () => {
  const b = disk();
  const was = b.call.bind(b);
  b.call = async (p) => (p["type"] === "read_stream" ? { error: "'v' holds no call 'read_stream' on 'files'", reason: "not_allowed" } : was(p));
  const { vm } = preview(b, { pinned: "docs/prd.pdf" });
  await settle();
  assert.deepEqual(vm.body.value, { k: "message", cls: "pv-error", text: "'v' holds no call 'read_stream' on 'files'" });
  vm.dispose();
});

test("a file that is not there is an error, a file deleted under it is a card that shows again if it comes back", async () => {
  const b = disk();
  const { vm, files } = preview(b);
  files.select({ path: "nope.txt", agent: null });
  await settle();
  assert.equal(vm.body.value.cls, "pv-error");
  files.select({ path: "a.txt", agent: null });
  await settle();
  b.remove("a.txt");
  await settle();
  assert.deepEqual(vm.body.value, { k: "card", lines: ["a.txt was deleted on disk", "it shows again if it comes back"] });
  assert.equal(vm.header.value.live, false);
  b.put("a.txt", "back\n");
  await settle();
  assert.equal(vm.body.value.text, "back\n");
  vm.dispose();
});

test("pinned, it ignores the tree; the chip pins what it shows and lets go again", async () => {
  const { vm, files, saved } = preview(disk(), { pinned: "a.txt" });
  await settle();
  assert.equal(vm.body.value.name, "a.txt");
  files.select({ path: "docs/readme.md", agent: null });
  await settle();
  assert.equal(vm.body.value.name, "a.txt", "a pinned preview does not follow");
  assert.equal(vm.header.value.pinned, true);
  await vm.togglePin();
  await settle();
  assert.equal(vm.header.value.pinned, false);
  assert.equal(vm.body.value.k, "markdown", "followed again: the tree's file shows");
  await vm.togglePin();
  assert.equal(vm.header.value.pinned, true);
  assert.deepEqual(saved[saved.length - 1], { follow: false, pinned: "docs/readme.md", mode: "file", path: "docs/readme.md" });
  vm.dispose();
});

test("Pin with nothing shown says to select a file; the note goes when the body changes", async () => {
  const { vm, files } = preview();
  await settle();
  vm.togglePin();
  assert.equal(vm.note.value, "nothing to pin: select a file first");
  files.select({ path: "a.txt", agent: null });
  await settle();
  assert.equal(vm.note.value, null);
  vm.dispose();
});

test("a large file is read a page at a time; the pager runs over the file's lines", async () => {
  const b = disk();
  b.put("big.txt", "line\n".repeat(250_000));
  const { vm, files } = preview(b);
  files.select({ path: "big.txt", agent: null });
  await settle();
  const first = vm.body.value;
  assert.equal(first.k, "large");
  assert.match(first.label, /^page 1\/\d+ · /);
  assert.equal(first.prev.off, true);
  assert.equal(first.next.off, false);
  await vm.page(first.next.to);
  assert.match(vm.body.value.label, /^page 2\//);
  vm.dispose();
});

test("an agent selected by id is shown live; one with no view of its own shows its name card", async () => {
  const { vm, files } = preview();
  files.select({ path: null, agent: "a1" });
  await settle();
  assert.deepEqual(vm.body.value, { k: "agent", agent: "a1" });
  assert.equal(vm.header.value.kind, "agent");
  assert.equal(vm.showsAgent("a1"), true);
  assert.equal(vm.showsAgent("a2"), false);
  assert.deepEqual(vm.noView("a1", "no view for chat.tools"), { card: { name: "a1", tag: "chat" } });
  assert.deepEqual(vm.noView("a1", "boom"), { error: "agent a1: boom" });
  files.select({ path: "a.txt", agent: null });
  await settle();
  assert.equal(vm.showsAgent("a1"), false);
  assert.equal(vm.body.value.k, "text");
  vm.dispose();
});

test("disposed, it lets go of every watch", async () => {
  const b = disk();
  const { vm, files } = preview(b);
  files.select({ path: "a.txt", agent: null });
  await settle();
  assert.equal(b.watched.size > 0, true);
  vm.dispose();
  await settle();
  assert.equal(b.watched.size, 0);
});

// ─── the opened file's bar (#1374) ─────────────────────────────────

test("the preview pinned to the opened file shows Back and its place among the card's files; any other preview shows neither", async () => {
  const went = [];
  const files = new FilesVM({ back: () => went.push("back"), openAmong: (p) => went.push(p) });
  const b = disk();
  const pinned = new PreviewVM({ bridge: b, hub: new WatchHub(b, b.subscribe), selfId: "pv1", persist: () => {}, files, state: { pinned: "a.txt" } });
  const other = new PreviewVM({ bridge: b, hub: new WatchHub(b, b.subscribe), selfId: "pv2", persist: () => {}, files, state: { pinned: "pic.png" } });
  const following = new PreviewVM({ bridge: b, hub: new WatchHub(b, b.subscribe), selfId: "pv3", persist: () => {}, files, state: {} });
  files.select({ path: "a.txt", agent: null });
  await settle();
  assert.equal(pinned.header.value.nav, null, "no file is opened");
  files.opened.value = { path: "a.txt", among: ["pic.png", "a.txt", "docs/readme.md"], at: 1 };
  assert.deepEqual(pinned.header.value.nav, { label: "2 of 3", prev: "pic.png", next: "docs/readme.md" });
  assert.equal(other.header.value.nav, null);
  assert.equal(following.header.value.nav, null, "a preview that follows the tree is not the opened file's");
  pinned.back();
  pinned.openAmong("docs/readme.md");
  assert.deepEqual(went, ["back", "docs/readme.md"]);
  // a file opened alone (from the file list): Back only
  files.opened.value = { path: "a.txt", among: ["a.txt"], at: 0 };
  assert.deepEqual(pinned.header.value.nav, { label: "", prev: null, next: null });
  files.opened.value = null;
  assert.equal(pinned.header.value.nav, null);
  for (const vm of [pinned, other, following]) vm.dispose();
});

// ─── a file opened at a line (#1374) ───────────────────────────────

/** A preview pinned to `path`, and `ask(line)`: the canvas says that file was opened, at `line` when given. */
function pinnedTo(path, b = disk()) {
  const { vm, files } = preview(b, { pinned: path });
  const ask = (line) => {
    files.opened.value = { path, among: [path], at: 0, ...(line === undefined ? {} : { line }) };
  };
  return { vm, files, ask };
}

test("a text file opened at a line says its row, whether its text came before or after; past the end it is the last row; no line moves nothing", async () => {
  const early = pinnedTo("a.txt");
  // opened before the text is here
  early.ask(2);
  assert.equal(early.vm.at.value, null, "nothing to scroll yet");
  await settle();
  assert.deepEqual(early.vm.at.value, { row: 1, rows: 3 });
  early.vm.dispose();
  const { vm, ask } = pinnedTo("a.txt");
  await settle();
  ask();
  await settle();
  assert.equal(vm.at.value, null, "opened with no line");
  ask(99);
  await settle();
  const last = vm.at.value;
  assert.deepEqual(last, { row: 2, rows: 3 });
  // the same line asked for again is shown again
  ask(99);
  await settle();
  assert.deepEqual(vm.at.value, last);
  assert.notEqual(vm.at.value, last, "a new object: the view scrolls again");
  vm.dispose();
});

test("the line is shown once for each time it was asked: a change on disk does not go back to it", async () => {
  const b = disk();
  const { vm, ask } = pinnedTo("a.txt", b);
  ask(2);
  await settle();
  const at = vm.at.value;
  b.put("a.txt", "zero\none\ntwo\n");
  await settle();
  assert.equal(vm.body.value.text, "zero\none\ntwo\n");
  assert.equal(vm.at.value, at);
  vm.dispose();
});

test("a Markdown file opened at a line is shown as its source at it; opened with none it is drawn as before", async () => {
  const { vm, ask } = pinnedTo("docs/readme.md");
  ask();
  await settle();
  assert.equal(vm.body.value.k, "markdown");
  ask(1);
  await settle();
  assert.equal(vm.body.value.k, "text");
  assert.deepEqual(vm.header.value.sourceChip, { active: true });
  assert.deepEqual(vm.at.value, { row: 0, rows: 2 });
  vm.dispose();
});

test("a large file opened at a line shows the page that holds it; past the end, its last page", async () => {
  const b = disk();
  b.put("big.txt", Array.from({ length: 150_500 }, (_, i) => `line ${i + 1}\n`).join(""));
  const { vm, ask } = pinnedTo("big.txt", b);
  ask(2042);
  await settle();
  assert.match(vm.body.value.label, /^page 3\//);
  assert.deepEqual(vm.at.value, { row: 41, rows: 1000 });
  assert.equal(vm.body.value.text.split("\n")[vm.at.value.row], "line 2042");
  ask(9_999_999);
  await settle();
  assert.match(vm.body.value.label, /^page 151\/151 /);
  assert.equal(vm.body.value.text.split("\n")[vm.at.value.row], "line 150500");
  vm.dispose();
});

test("a picture, a PDF, a binary and a folder ignore the line; so does a preview that is not the opened file's", async () => {
  for (const path of ["pic.png", "docs/prd.pdf", "a.zip", "docs"]) {
    const { vm, ask } = pinnedTo(path);
    await settle();
    const body = vm.body.value;
    ask(3);
    await settle();
    assert.equal(vm.at.value, null, path);
    assert.equal(vm.body.value, body, path);
    vm.dispose();
  }
  const { vm, files } = preview();
  files.select({ path: "a.txt", agent: null });
  files.opened.value = { path: "a.txt", among: ["a.txt"], at: 0, line: 2 };
  await settle();
  assert.equal(vm.at.value, null, "it follows the tree");
  vm.dispose();
});

// ─── a file that changes again and again (#1521) ────────────────────

/** A preview pinned to `path` of `b`, over a line of 100 ms and `speed` MB/s. */
function overLine(t, b, path, speed = 2) {
  const line = new SlowLine(t, { rtt: 100, speed });
  const calls = [];
  const bytes = (r) => 200 + (r["bytes"]?.length ?? JSON.stringify(r["lines"] ?? "").length);
  const bridge = { call: (p) => (calls.push(p), line.call(() => b.call(p), bytes)) };
  const files = new FilesVM({});
  const vm = new PreviewVM({ bridge, hub: new WatchHub(bridge, b.subscribe), selfId: "pv1", persist: () => {}, files, state: { pinned: path } });
  return { line, calls, vm };
}

test("a picture that changes ten times while it is read is not sent ten times: the read overtaken stops, one more follows, and the newest is shown", async (t) => {
  const b = disk();
  const body = (i) => String(i % 10).repeat(3_000_000);
  b.put("plot.png", body(0));
  const { line, vm } = overLine(t, b, "plot.png", 10);
  await line.drain();
  assert.equal(said(vm.body.value).bytes, body(0));
  const sent = line.sent;
  for (let i = 1; i <= 10; i++) line.at(line.now + 300 * i, () => b.put("plot.png", body(i)));
  await line.drain();
  assert.equal(said(vm.body.value).bytes, body(10), "the newest is shown");
  const times = (line.sent - sent) / 3_000_000;
  t.diagnostic(`sent ${times.toFixed(1)} times over`);
  assert.ok(times <= 4, `the picture was sent ${times.toFixed(1)} times over`);
  vm.dispose();
});

test("a file that is written without a rest is shown when it is opened, or said to change, not only once the writes end", async (t) => {
  const body = (i) => String(i % 10).repeat(600_000);
  for (const [path, write] of [["plot.png", body], ["train.log", (i) => `${i} `.padEnd(39, "x").concat("\n").repeat(15_000)]]) {
    const b = disk();
    b.put(path, write(0));
    const { line, vm } = overLine(t, b, path);
    const seen = [];
    for (let i = 1; i <= 60; i++) {
      line.at(line.now + 250 * i, () => {
        b.put(path, write(i));
        // a text whose pages are of several states is not shown, it says so
        seen.push(vm.body.value.k !== "message" || vm.body.value.text.includes("kept changing"));
      });
    }
    await line.drain();
    t.diagnostic(`${path}: ${seen.indexOf(true)} writes before something was shown`);
    assert.ok(seen.slice(0, 30).includes(true), `${path}: nothing was shown while it was written`);
    const last = vm.body.value;
    assert.equal(path === "plot.png" ? said(last).bytes : last.text, write(60), "the newest is shown at the end");
    vm.dispose();
  }
});

test("a long text that changes ten times is read one read at a time", async (t) => {
  const b = disk();
  const body = (i) => `${i} `.padEnd(39, "x").concat("\n").repeat(20_000);
  b.put("long.txt", body(0));
  const { line, calls, vm } = overLine(t, b, "long.txt");
  await line.drain();
  const from = calls.length;
  for (let i = 1; i <= 10; i++) line.at(line.now + 250 * i, () => b.put("long.txt", body(i)));
  await line.drain();
  assert.equal(vm.body.value.text, body(10), "the newest is shown");
  const pages = calls.slice(from).filter((c) => c["type"] === "read");
  // a page of a read that is not its first, asked for after a newer read began
  const older = pages.filter((c, i) => c["offset"] !== 0 && c["offset"] < pages[i - 1]?.["offset"]).length;
  t.diagnostic(`${pages.length} pages, ${older} of a read beside a newer one`);
  assert.ok(older === 0, `${pages.length} pages were asked for, ${older} of them for a read beside a newer one`);
  vm.dispose();
});

test("a short text written every 30 ms is shown as it grows, one read at a time, and its last state at the end", async (t) => {
  const b = disk();
  b.put("log.txt", "0\n");
  const { line, calls, vm } = overLine(t, b, "log.txt");
  await line.drain();
  const from = calls.length;
  let shown = 0, last = vm.body.value.text;
  for (let i = 1; i <= 40; i++) {
    line.at(line.now + 30 * i, () => {
      b.put("log.txt", `${b.files.get("log.txt")}${i}\n`);
      if (vm.body.value.text !== last) [shown, last] = [shown + 1, vm.body.value.text];
    });
  }
  await line.drain();
  assert.equal(vm.body.value.text, Array.from({ length: 41 }, (_, i) => `${i}\n`).join(""));
  const reads = calls.slice(from).filter((c) => c["type"] === "read").length;
  t.diagnostic(`${shown} states shown, ${reads} reads`);
  assert.ok(shown >= 4 && reads <= 8, `${shown} states were shown while it was written, with ${reads} reads and ${calls.length - from - reads} looks at its folder`);
  vm.dispose();
});

test("a file deleted while it is read anew is shown as deleted, and read again when it is back", async (t) => {
  const b = disk();
  b.chunk = 32 * 1024;
  b.put("plot.png", "1".repeat(1_000_000));
  const { line, calls, vm } = overLine(t, b, "plot.png");
  await line.drain();
  b.put("plot.png", "2".repeat(1_000_000));
  const from = calls.length;
  await line.drain(() => calls.length >= from + 4);
  b.remove("plot.png");
  const then = calls.length;
  await line.drain();
  assert.deepEqual(vm.body.value, { k: "card", lines: ["plot.png was deleted on disk", "it shows again if it comes back"] });
  assert.equal(calls.length, then, "nothing more was asked for");
  b.put("plot.png", "3".repeat(1_000_000));
  await line.drain();
  assert.equal(said(vm.body.value).bytes, "3".repeat(1_000_000));
  vm.dispose();
});

test("another file picked, or the preview closed, while a file is read: its read stops", async (t) => {
  const b = disk();
  b.chunk = 32 * 1024;
  b.put("plot.png", "1".repeat(1_000_000));
  for (const leave of [(vm) => void vm.pin("a.txt"), (vm) => vm.dispose()]) {
    const { line, calls, vm } = overLine(t, b, "plot.png");
    const pieces = () => calls.filter((c) => c["type"] === "read_stream").length;
    await line.drain(() => pieces() >= 10);
    const was = pieces();
    leave(vm);
    await line.drain();
    assert.equal(pieces(), was, "no further piece");
    vm.dispose();
  }
});
