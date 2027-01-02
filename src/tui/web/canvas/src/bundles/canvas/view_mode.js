// THE CANVAS'S VIEW SWITCH: `fit | col | spatial` (#905). Pure: no DOM, no socket.
//
//   fit      the selected agent fills the canvas pane (the default)
//   col      the cells one under another, in one dock (`dock_page.js`)
//   spatial  the free canvas
//
// A canvas whose record names no sidebar is the free canvas alone (#1366): `spatial`, and `col` on a tab
// narrower than 768px; it draws no switch and keeps no choice.
//
// The choice is the browser's: it lives in `localStorage`, under a key of the canvas, never in a
// record. A tab narrower than 768px is forced to `col`, whatever was chosen (the choice is kept).

import { layoutFor } from "./layout.js";

export const VIEW_MODES = ["fit", "col", "spatial"];
export const DEFAULT_MODE = "fit";

/** What the switch calls each. */
export const MODE_NAMES = { fit: "One", col: "Columns", spatial: "Free" };

/** The strip the columns leave at the canvas's top for the switches (under 768px: the lists' button, and day and night). */
export const SWITCH_H = 58;

/** The page-bus topic the agents list talks to its host on. */
export const SIDEBAR_TOPIC = "sidebar";

export const isMode = (v) => VIEW_MODES.includes(v);

/** The key a canvas's choice is kept under. */
export const modeKey = (canvas) => `fantastic:canvas:${canvas}:view`;

/** The remembered choice: `fit` when none was made, the store is absent or it holds nonsense. */
export function readMode(store, canvas) {
  try {
    const v = store?.getItem(modeKey(canvas));
    return isMode(v) ? v : DEFAULT_MODE;
  } catch {
    return DEFAULT_MODE;
  }
}

/** Keeps the choice; a store that refuses (private mode, full) is the same as none. */
export function writeMode(store, canvas, mode) {
  try {
    store?.setItem(modeKey(canvas), mode);
  } catch {
    /* the choice lasts as long as the page */
  }
}

/** The mode a tab `width` px wide draws: portrait width forces `col`. */
export const effectiveMode = (chosen, width) => (layoutFor(width) === "column" ? "col" : chosen);

/** The box fit gives the selected agent: the pane, whole (the switch lies over the end of its head). */
export function fitRect(width, height) {
  return { x: 0, y: 0, width: Math.max(0, width), height: Math.max(0, height) };
}

/** The agent a `sidebar` bus message selects (null: it selects none). */
export function selectedBy(msg) {
  const m = msg;
  return m !== null && typeof m === "object" && m["type"] === "select" && typeof m["id"] === "string" && m["id"] !== "" ? m["id"] : null;
}

/** The key a guest (an agent that is no cell here) is mounted under: never the agent's own, which the page may hold. */
export const guestKey = (id) => `guest:${id}`;

/**
 * The agent a bus message selects FOR FIT: a `select` from this page's own list (not another tab's), naming
 * neither the canvas itself nor an agent the page mounts for itself (`own`, or the list that said it).
 */
export function fitSelect(msg, from, remote, own) {
  if (remote || from === null) return null;
  const id = selectedBy(msg);
  return id === null || id === from || own.includes(id) ? null : id;
}

/** The camera spatial gets back on leaving col: what it held before col, else the plain one. */
export const cameraAfterCol = (before) => (before !== null ? { ...before } : { z: 1, ox: 0, oy: 0 });

/** The agent fit has picked once `gone` is deleted: none (the first cell shows) when it was the one. */
export const pickedAfterDelete = (picked, gone) => (picked === gone ? null : picked);

/** The agent fit shows: the one picked, else the first of the canvas's agents (null: there is none). */
export const fitTarget = (picked, first) => picked ?? first[0] ?? null;
