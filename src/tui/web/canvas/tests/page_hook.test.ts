import { test } from "node:test";
import assert from "node:assert/strict";
import { HOOK, VIEWPORT_WIDTHS, checkSet, installPageHook, pageState } from "../src/bundles/canvas/page_hook.ts";
import type { HookWindow, PageHandle, PageHook } from "../src/bundles/canvas/page_hook.ts";
import { effectiveMode } from "../src/bundles/canvas/view_mode.ts";
import type { ViewMode } from "../src/bundles/canvas/view_mode.ts";
import { filesShown, showing } from "../src/bundles/files/files_deps.ts";
import type { Shown } from "../src/bundles/files/files_deps.ts";
import type { Cell } from "../src/bundles/canvas/canvas.ts";

// THE DEBUG PAGE HOOK (#922): `window.__fantastic.state()` is the page's semantic state, and
// `set({skin, view_mode, viewport})` switches in place and resolves once the page has drawn two
// frames. The page's side is a handle; here it is a fake that records what the hook asked of it.

const cell = (id: string, place: Partial<Cell["place"]> = {}, handler_module = "chat.tools"): Cell => ({
  id,
  display_name: id.toUpperCase(),
  handler_module,
  has_renderer: true,
  delete_lock: false,
  place: { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false, pin: false, ...place },
});

interface Fake extends PageHandle {
  asked: string[];
  mode: ViewMode;
  skinName: string;
  pick: string | null;
  files: Shown[];
}

const handle = (cells: Cell[], order: string[], frames: string[]): Fake => {
  const h: Fake = {
    asked: [],
    mode: "fit",
    skinName: "dark",
    pick: null,
    files: [],
    canvas: "canvas_root",
    cells: () => cells,
    order: () => order,
    frames: () => frames,
    picked: () => h.pick,
    chosenMode: () => h.mode,
    shownMode: (width) => effectiveMode(h.mode, width),
    skin: () => h.skinName,
    openFiles: () => h.files,
    setSkin: (name) => {
      h.asked.push(`skin ${name}`);
      h.skinName = name;
    },
    setMode: (mode) => {
      h.asked.push(`mode ${mode}`);
      h.mode = mode;
    },
  };
  return h;
};

/** A window: its own `innerWidth`, the `resize` events it was sent, and animation frames run by hand. */
class FakeWindow extends EventTarget implements HookWindow {
  innerWidth = 1400;
  resizes = 0;
  private queued: Array<(t: number) => void> = [];
  constructor() {
    super();
    this.addEventListener("resize", () => this.resizes++);
  }
  requestAnimationFrame(cb: (t: number) => void): number {
    this.queued.push(cb);
    return this.queued.length;
  }
  /** Draw one frame: every callback queued before it runs. */
  frame(): void {
    const now = this.queued;
    this.queued = [];
    for (const cb of now) cb(0);
  }
  get pending(): number {
    return this.queued.length;
  }
}

/** The event loop's next turn: every promise reaction queued so far has run. */
const turn = (): Promise<void> => new Promise((done) => setImmediate(done));

/** `p` resolved, the frames it waits for drawn one at a time. */
async function settle<T>(win: FakeWindow, p: Promise<T>): Promise<T> {
  let done = false;
  void p.then(
    () => (done = true),
    () => (done = true),
  );
  for (let i = 0; i < 4 && !done; i++) {
    await turn();
    win.frame();
  }
  return p;
}

test("state(): the cells in the canvas's order, each with its agent and its place flags, and the frames drawn", () => {
  const cells = [cell("b"), cell("a", { min: true, pin: true }), cell("z", { hidden: true }, "terminal.tools"), cell("c", { max: true })];
  const s = pageState(handle(cells, ["c", "a", "gone"], ["a", "c", "guest_x"]), 1400, false);
  assert.deepEqual(Object.keys(s), ["canvas", "selected", "view_mode", "cells", "frames", "open_files", "skin", "viewport"]);
  assert.equal(s.canvas, "canvas_root");
  // `order` first (cells only), then the rest by id
  assert.deepEqual(
    s.cells.map((c) => c.id),
    ["c", "a", "b", "z"],
  );
  assert.deepEqual(s.cells[1], { id: "a", handler_module: "chat.tools", display_name: "A", hidden: false, min: true, max: false, pin: true, drawn: true });
  assert.deepEqual(s.cells[3], { id: "z", handler_module: "terminal.tools", display_name: "Z", hidden: true, min: false, max: false, pin: false, drawn: false });
  assert.equal(s.cells[0]!.max, true);
  assert.deepEqual(s.frames, ["a", "c", "guest_x"]);
  assert.deepEqual(s.open_files, []);
  assert.equal(s.skin, "dark");
});

test("state(): the selected agent is the list's pick, else the first cell shown, else none", () => {
  const cells = [cell("a", { hidden: true }), cell("b"), cell("c")];
  const h = handle(cells, ["a", "b", "c"], []);
  assert.equal(pageState(h, 1400, false).selected, "b", "a hidden first cell is not the one shown");
  h.pick = "c";
  assert.equal(pageState(h, 1400, false).selected, "c");
  h.pick = "guest";
  assert.equal(pageState(h, 1400, false).selected, "guest", "a pick that is no cell here (a guest) is still the one selected");
  assert.equal(pageState(handle([], [], []), 1400, false).selected, null);
  assert.equal(pageState(handle([cell("a", { hidden: true })], [], []), 1400, false).selected, null);
});

test("state(): the view mode chosen and the one drawn; the viewport class follows the width", () => {
  const h = handle([cell("a")], [], ["a"]);
  h.mode = "spatial";
  const wide = pageState(h, 1400, false);
  assert.deepEqual(wide.view_mode, { chosen: "spatial", shown: "spatial" });
  assert.deepEqual(wide.viewport, { class: "free", width: 1400, forced: false });
  const narrow = pageState(h, 767, true);
  assert.deepEqual(narrow.view_mode, { chosen: "spatial", shown: "col" }, "a tab under 768px draws col, the choice kept");
  assert.deepEqual(narrow.viewport, { class: "column", width: 767, forced: true });
  assert.equal(pageState(h, 768, false).viewport.class, "free");
});

test("state(): open files are each previewer's file, by cell", () => {
  const h = handle([], [], []);
  h.files = [
    { cell: "pv_2", path: "src/b.ts", follow: false },
    { cell: "pv_1", path: null, follow: true },
  ];
  assert.deepEqual(pageState(h, 1400, false).open_files, [
    { cell: "pv_1", path: null, follow: true },
    { cell: "pv_2", path: "src/b.ts", follow: false },
  ]);
});

test("the files shown: a previewer reports live, and its stop removes only its own report", () => {
  let path: string | null = "a.md";
  const off = showing("pv_t1", () => ({ cell: "pv_t1", path, follow: true }));
  assert.deepEqual(
    filesShown().filter((f) => f.cell === "pv_t1"),
    [{ cell: "pv_t1", path: "a.md", follow: true }],
  );
  path = "b.md";
  assert.equal(filesShown().find((f) => f.cell === "pv_t1")?.path, "b.md", "read when asked, not when registered");
  // a remount under the same cell: the old stop leaves the new report
  const off2 = showing("pv_t1", () => ({ cell: "pv_t1", path: "c.md", follow: false }));
  off();
  assert.equal(filesShown().find((f) => f.cell === "pv_t1")?.path, "c.md");
  off2();
  assert.equal(filesShown().find((f) => f.cell === "pv_t1"), undefined);
});

test("set: every key and value checked; a refusal names what is wrong", () => {
  assert.deepEqual(checkSet({}), { ok: true, req: {} });
  assert.deepEqual(checkSet({ skin: "day", view_mode: "col", viewport: "column" }), { ok: true, req: { skin: "day", view_mode: "col", viewport: "column" } });
  assert.deepEqual(checkSet({ viewport: null }), { ok: true, req: { viewport: null } });
  const refused = (req: unknown, says: RegExp): void => {
    const c = checkSet(req);
    assert.equal(c.ok, false, JSON.stringify(req));
    if (!c.ok) assert.match(c.error, says);
  };
  refused(null, /takes an object/);
  refused([], /takes an object/);
  refused("fit", /takes an object/);
  refused({ zoom: 2 }, /unknown key "zoom"/);
  refused({ skin: "neon" }, /skin "neon" is no stock skin \(day, dark, glass\)/);
  refused({ skin: 1 }, /skin 1/);
  refused({ view_mode: "grid" }, /view_mode "grid" is none of fit, col, spatial/);
  refused({ viewport: "phone" }, /viewport "phone" is none of column, free, null/);
});

test("the hook is installed under window.__fantastic", () => {
  const win = new FakeWindow();
  const hook = installPageHook(win, handle([cell("a")], [], ["a"]));
  assert.equal(HOOK, "__fantastic");
  assert.equal((win as unknown as Record<string, PageHook>)[HOOK], hook);
  assert.equal(hook.state().cells[0]!.id, "a");
});

test("set skin and view_mode: the page's own switches, then the state once two frames are drawn", async () => {
  const win = new FakeWindow();
  const h = handle([cell("a")], [], ["a"]);
  const hook = installPageHook(win, h);
  let done = false;
  const p = hook.set({ skin: "day", view_mode: "spatial" });
  void p.then(() => (done = true));
  assert.deepEqual(h.asked, ["skin day", "mode spatial"], "switched at once, skin first");
  await turn();
  win.frame();
  await turn();
  assert.equal(done, false, "one frame drawn is not settled");
  win.frame();
  const s = await p;
  assert.equal(s.skin, "day");
  assert.deepEqual(s.view_mode, { chosen: "spatial", shown: "spatial" });
  assert.equal(win.resizes, 0, "no viewport asked, no resize");
  assert.equal(win.pending, 0);
});

test("set viewport: the width forced in place with one resize; null gives the window its own width back", async () => {
  const win = new FakeWindow();
  const h = handle([cell("a")], [], ["a"]);
  const hook = installPageHook(win, h);
  let s = await settle(win, hook.set({ viewport: "column" }));
  assert.equal(win.innerWidth, VIEWPORT_WIDTHS.column);
  assert.equal(win.resizes, 1);
  assert.deepEqual(s.viewport, { class: "column", width: 390, forced: true });
  assert.equal(s.view_mode.shown, "col");
  // the same class again: no resize
  s = await settle(win, hook.set({ viewport: "column" }));
  assert.equal(win.resizes, 1);
  s = await settle(win, hook.set({ viewport: "free" }));
  assert.deepEqual(s.viewport, { class: "free", width: 1280, forced: true });
  assert.equal(win.resizes, 2);
  s = await settle(win, hook.set({ viewport: null }));
  assert.equal(win.innerWidth, 1400, "the window's own width");
  assert.deepEqual(s.viewport, { class: "free", width: 1400, forced: false });
  assert.equal(win.resizes, 3);
  win.innerWidth = 1000;
  assert.equal(hook.state().viewport.width, 1000, "the window's own property again, writable as before");
});

test("set refused: it rejects with the reason, and nothing is switched", async () => {
  const win = new FakeWindow();
  const h = handle([cell("a")], [], ["a"]);
  const hook = installPageHook(win, h);
  await assert.rejects(hook.set({ skin: "day", viewport: "phone" }), /viewport "phone"/);
  await assert.rejects(hook.set({ view_mode: "col", extra: true }), /unknown key "extra"/);
  assert.deepEqual(h.asked, []);
  assert.equal(win.resizes, 0);
  assert.equal(win.innerWidth, 1400);
  assert.equal(win.pending, 0, "no frame waited for");
});
