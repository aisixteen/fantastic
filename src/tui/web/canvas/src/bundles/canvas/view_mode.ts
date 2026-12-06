// THE CANVAS'S VIEW SWITCH: `fit | col | spatial` (#905). Pure: no DOM, no socket.
//
//   fit      the selected agent fills the canvas pane (the default)
//   col      the cells as one column (the mobile column, `layout.ts`)
//   spatial  the free canvas
//
// The choice is the browser's: it lives in `localStorage`, under a key of the canvas, never in a
// record. A tab narrower than 768px is forced to `col`, whatever was chosen (the choice is kept).

import { layoutFor } from "./layout.ts";
import type { Rect } from "./layout.ts";

export type ViewMode = "fit" | "col" | "spatial";

export const VIEW_MODES: readonly ViewMode[] = ["fit", "col", "spatial"];
export const DEFAULT_MODE: ViewMode = "fit";

/** The strip at the canvas's top the switch sits in (as tall as the sidebar's show/hide controls). */
export const SWITCH_H = 28;

/** The page-bus topic the agents list talks to its host on. */
export const SIDEBAR_TOPIC = "sidebar";

/** What the browser's `localStorage` is to this: nothing else is asked of it. */
export interface Memory {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export const isMode = (v: unknown): v is ViewMode => VIEW_MODES.includes(v as ViewMode);

/** The key a canvas's choice is kept under. */
export const modeKey = (canvas: string): string => `fantastic:canvas:${canvas}:view`;

/** The remembered choice: `fit` when none was made, the store is absent or it holds nonsense. */
export function readMode(store: Memory | null, canvas: string): ViewMode {
  try {
    const v = store?.getItem(modeKey(canvas));
    return isMode(v) ? v : DEFAULT_MODE;
  } catch {
    return DEFAULT_MODE;
  }
}

/** Keeps the choice; a store that refuses (private mode, full) is the same as none. */
export function writeMode(store: Memory | null, canvas: string, mode: ViewMode): void {
  try {
    store?.setItem(modeKey(canvas), mode);
  } catch {
    /* the choice lasts as long as the page */
  }
}

/** The mode a tab `width` px wide draws: portrait width forces `col`. */
export const effectiveMode = (chosen: ViewMode, width: number): ViewMode => (layoutFor(width) === "column" ? "col" : chosen);

/** The box fit gives the selected agent: the pane less the switch's strip. */
export function fitRect(width: number, height: number): Rect {
  return { x: 0, y: SWITCH_H, width: Math.max(0, width), height: Math.max(0, height - SWITCH_H) };
}

/** The agent a `sidebar` bus message selects (null: it selects none). */
export function selectedBy(msg: unknown): string | null {
  const m = msg as Record<string, unknown> | null;
  return m !== null && typeof m === "object" && m["type"] === "select" && typeof m["id"] === "string" && m["id"] !== "" ? m["id"] : null;
}

/** The key a guest (an agent that is no cell here) is mounted under: never the agent's own, which the page may hold. */
export const guestKey = (id: string): string => `guest:${id}`;

/**
 * The agent a bus message selects FOR FIT: a `select` from this page's own list (not another tab's), naming
 * neither the canvas itself nor an agent the page mounts for itself (`own`, or the list that said it).
 */
export function fitSelect(msg: unknown, from: string | null, remote: boolean, own: readonly string[]): string | null {
  if (remote || from === null) return null;
  const id = selectedBy(msg);
  return id === null || id === from || own.includes(id) ? null : id;
}

/** The zoom of the column: the pane's width over the column's; a wide (desktop) pane never scales it up. */
export const columnZoom = (paneWidth: number, columnWidth: number, gutter: number, wide: boolean): number => {
  const z = (paneWidth - 2 * gutter) / columnWidth;
  return wide ? Math.min(z, 1) : z;
};

export interface Camera {
  z: number;
  ox: number;
  oy: number;
}

/** The camera spatial gets back on leaving col: what it held before col, else the plain one. */
export const cameraAfterCol = (before: Camera | null): Camera => (before !== null ? { ...before } : { z: 1, ox: 0, oy: 0 });

/** The agent fit has picked once `gone` is deleted: none (the first cell shows) when it was the one. */
export const pickedAfterDelete = (picked: string | null, gone: string): string | null => (picked === gone ? null : picked);

/** The agent fit shows: the one picked, else the first of the canvas's agents (null: there is none). */
export const fitTarget = (picked: string | null, first: readonly string[]): string | null => picked ?? first[0] ?? null;

/** The switch's own state: the chosen mode, kept; `onChange` hears each change. */
export function viewSwitch(store: Memory | null, canvas: string, onChange: (mode: ViewMode) => void = () => {}) {
  let mode = readMode(store, canvas);
  return {
    mode: (): ViewMode => mode,
    /** the mode a tab `width` px wide draws */
    shown: (width: number): ViewMode => effectiveMode(mode, width),
    /** choose a mode: kept, and announced once (a mode already chosen is no change) */
    set(next: ViewMode): void {
      if (!isMode(next) || next === mode) return;
      mode = next;
      writeMode(store, canvas, mode);
      onChange(mode);
    },
  };
}
