// THE DEBUG PAGE HOOK (#922): `window.__fantastic`, the page's state for tests, and the switches
// tests set in place (no relaunch). DEBUG BUILDS ONLY: `canvas.js` imports and installs it inside
// `if (FANTASTIC_DEBUG)`, which `scripts/pack.sh` defines from PACK_PROFILE (debug: true,
// release: false); esbuild drops the false branch, so a release pack never bundles this module,
// and `pack.sh` fails a release pack that names the hook.
//
//   state()                              the semantic page state (`PageState`)
//   set({skin, view_mode, viewport})     switch in place; resolves with `state()` once the page
//                                        has drawn two frames after the switch
//
// The page lends the hook its own reads and switches (`PageHandle`); this module adds the state's
// shape and the checks. `pageState` and `checkSet` are pure; `installPageHook` touches only the
// window it is given.

import { fitTarget, isMode, VIEW_MODES } from "./view_mode.js";
import { layoutFor, ordered } from "./layout.js";
import { STOCK_SKINS } from "../skin/stock.js";

/** The global the hook is installed under. */
export const HOOK = "__fantastic";

/** The width `set({viewport})` gives each class: a phone, and a desktop tab. */
export const VIEWPORT_WIDTHS = { column: 390, free: 1280 };

/** The page state at tab width `width` (`forced`: that width is `set({viewport})`'s). */
export function pageState(h, width, forced) {
  const all = h.cells();
  const byId = new Map(all.map((c) => [c.id, c]));
  const ids = ordered(h.order(), byId.keys());
  const frames = [...h.frames()].sort();
  const drawn = new Set(frames);
  const shown = ids.filter((id) => byId.get(id).place.hidden !== true);
  return {
    canvas: h.canvas,
    selected: fitTarget(h.picked(), shown),
    view_mode: { chosen: h.chosenMode(), shown: h.shownMode(width) },
    cells: ids.map((id) => {
      const c = byId.get(id);
      return {
        id,
        handler_module: c.handler_module,
        display_name: c.display_name,
        hidden: c.place.hidden,
        min: c.place.min,
        max: c.place.max,
        drawn: drawn.has(id),
      };
    }),
    frames,
    open_files: [...h.openFiles()].sort((a, b) => (a.cell < b.cell ? -1 : a.cell > b.cell ? 1 : 0)),
    skin: h.skin(),
    viewport: { class: layoutFor(width), width, forced },
  };
}

const SET_KEYS = ["skin", "view_mode", "viewport"];

/** `req` as a `SetRequest`, or the first thing wrong with it. Nothing is switched by a refused request. */
export function checkSet(req) {
  if (req === null || typeof req !== "object" || Array.isArray(req)) return { ok: false, error: "set takes an object {skin, view_mode, viewport}" };
  const r = req;
  const unknown = Object.keys(r).find((k) => !SET_KEYS.includes(k));
  if (unknown !== undefined) return { ok: false, error: `set: unknown key ${JSON.stringify(unknown)} (keys: ${SET_KEYS.join(", ")})` };
  const out = {};
  if ("skin" in r) {
    const names = STOCK_SKINS.map((s) => s.name);
    if (typeof r["skin"] !== "string" || !names.includes(r["skin"])) return { ok: false, error: `set: skin ${JSON.stringify(r["skin"])} is no stock skin (${names.join(", ")})` };
    out.skin = r["skin"];
  }
  if ("view_mode" in r) {
    if (!isMode(r["view_mode"])) return { ok: false, error: `set: view_mode ${JSON.stringify(r["view_mode"])} is none of ${VIEW_MODES.join(", ")}` };
    out.view_mode = r["view_mode"];
  }
  if ("viewport" in r) {
    const v = r["viewport"];
    if (v !== null && v !== "column" && v !== "free") return { ok: false, error: `set: viewport ${JSON.stringify(v)} is none of column, free, null` };
    out.viewport = v;
  }
  return { ok: true, req: out };
}

/**
 * Install the hook on `win` under `HOOK`. A forced viewport replaces `win.innerWidth` (a
 * replaceable attribute of a window) with the class's width and dispatches `resize`, so the page's
 * own `resize` path lays it out; `viewport: null` puts the window's own `innerWidth` back. Element
 * sizes and CSS media queries keep the real window's size: a test of the look sizes the real
 * window.
 */
export function installPageHook(win, h) {
  const own = Object.getOwnPropertyDescriptor(win, "innerWidth");
  let forced = null;
  const frame = () => new Promise((done) => win.requestAnimationFrame(() => done()));
  const hook = {
    state: () => pageState(h, win.innerWidth, forced !== null),
    async set(req) {
      const c = checkSet(req);
      if (!c.ok) throw new Error(c.error);
      const { skin, view_mode, viewport } = c.req;
      if (viewport !== undefined && viewport !== forced) {
        if (viewport === null) {
          if (own !== undefined) Object.defineProperty(win, "innerWidth", own);
          else delete win.innerWidth;
        } else {
          Object.defineProperty(win, "innerWidth", { value: VIEWPORT_WIDTHS[viewport], configurable: true, enumerable: true, writable: true });
        }
        forced = viewport;
        win.dispatchEvent(new Event("resize"));
      }
      if (skin !== undefined) h.setSkin(skin);
      if (view_mode !== undefined) h.setMode(view_mode);
      // settled: the page has drawn two frames since the switch
      await frame();
      await frame();
      return hook.state();
    },
  };
  Object.defineProperty(win, HOOK, { value: hook, configurable: true });
  return hook;
}
