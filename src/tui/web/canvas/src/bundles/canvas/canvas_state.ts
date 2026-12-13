// THE CANVAS PAGE'S STATE (#923): the logic of `canvas.ts` as pure functions. Inputs (the canvas's
// `state` reply and its events, the agents list's picks, clicks and keys, the pane's size) go in;
// display state (flags, strings, lists, rects, the calls to send) comes out. No DOM, no socket:
// `canvas.ts` reads its inputs off the page, calls these and binds what they return.

import { DEFAULT_BG_SOURCE } from "./default_bg.ts";
import { exactLine } from "./action_popup.ts";
import type { Pick, Presets } from "./action_popup.ts";
import { COLUMN, layoutFor, ordered, reorder, stack } from "./layout.ts";
import type { Layout, Rect } from "./layout.ts";
import { VIEW_MODES, cameraAfterCol, columnZoom, effectiveMode, fitRect, fitTarget, guestKey } from "./view_mode.ts";
import type { Camera, ViewMode } from "./view_mode.ts";
import type { Box } from "./frame_controls.ts";
import type { DragItem } from "../files/drag.ts";
import { nameOf } from "../files/paths.ts";

// ─── the wire ─────────────────────────────────────────────────────

/** A cell's placement, as the canvas keeps it. */
export interface Place {
  x: number;
  y: number;
  w: number;
  h: number;
  hidden: boolean;
  min: boolean;
  max: boolean;
  pin: boolean;
}

/** A child of the canvas, as its `state` and `frame` say. */
export interface Cell {
  id: string;
  display_name: string;
  handler_module: string;
  has_renderer: boolean;
  delete_lock: boolean;
  place: Place;
}

/** The canvas's `state` reply. */
export interface CanvasState {
  canvas: string;
  display_name: string;
  cells: Cell[];
  order: string[];
  bg: { source: string | null };
  skin: string | null;
  terminal_renderer: string;
}

const num = (v: unknown, d: number): number => (typeof v === "number" && Number.isFinite(v) ? v : d);
const text = (v: unknown, d: string): string => (typeof v === "string" ? v : d);
const obj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);

/** A cell off the wire, every field defaulted (null: not a cell). */
export function cellOf(raw: unknown): Cell | null {
  const r = raw as Record<string, unknown> | null;
  if (r === null || typeof r !== "object" || typeof r["id"] !== "string" || r["id"] === "") return null;
  const p = (r["place"] ?? {}) as Record<string, unknown>;
  return {
    id: r["id"],
    display_name: text(r["display_name"], ""),
    handler_module: text(r["handler_module"], ""),
    has_renderer: r["has_renderer"] === true,
    delete_lock: r["delete_lock"] === true,
    place: {
      x: num(p["x"], 0),
      y: num(p["y"], 0),
      w: num(p["w"], 480),
      h: num(p["h"], 320),
      hidden: p["hidden"] === true,
      min: p["min"] === true,
      max: p["max"] === true,
      pin: p["pin"] === true,
    },
  };
}

/** The canvas's `state` reply, every field defaulted; a refusal is thrown. */
export function stateOf(raw: unknown, canvas: string): CanvasState {
  const r = raw as Record<string, unknown> | null;
  if (r === null || typeof r !== "object") throw new Error(`the canvas ${canvas} answered no state`);
  if (typeof r["error"] === "string") throw new Error(`the canvas ${canvas} refused its state: ${r["error"]}`);
  const bg = (r["bg"] ?? {}) as Record<string, unknown>;
  return {
    canvas: text(r["canvas"], canvas),
    display_name: text(r["display_name"], canvas),
    cells: (Array.isArray(r["cells"]) ? r["cells"] : []).map(cellOf).filter((c): c is Cell => c !== null),
    order: (Array.isArray(r["order"]) ? r["order"] : []).filter((x): x is string => typeof x === "string"),
    bg: { source: typeof bg["source"] === "string" ? bg["source"] : null },
    skin: typeof r["skin"] === "string" ? r["skin"] : null,
    terminal_renderer: text(r["terminal_renderer"], "auto"),
  };
}

/** The canvas's `presets` reply (null: none, or a refusal). */
export function presetsOf(raw: unknown): Presets | null {
  const r = raw as Record<string, unknown> | null;
  if (r === null || typeof r !== "object" || typeof r["error"] === "string") return null;
  const rec = r["records"] as Record<string, unknown> | undefined;
  return {
    ...(obj(rec) && obj(rec["terminal"]) && obj(rec["file"]) ? { records: { terminal: rec["terminal"], file: rec["file"] } } : {}),
    ...(typeof r["sidebar"] === "string" ? { sidebar: r["sidebar"] } : {}),
    ...(typeof r["programs"] === "string" ? { programs: r["programs"] } : {}),
  };
}

/** The background a canvas state draws: its `bg.source`, the stock one when none is set, nothing for "". */
export const bgSourceOf = (bg: { source: string | null }): string => (bg.source === null ? DEFAULT_BG_SOURCE : bg.source);

/** What the background canvas draws: `drawn` (and its source) under a web backdrop, `none` (no source) under a native one. */
export const bgOf = (web: boolean, bg: { source: string | null }): { background: "drawn" | "none"; source: string } =>
  web ? { background: "drawn", source: bgSourceOf(bg) } : { background: "none", source: "" };

// ─── the model: the canvas as its state and events say, and fit's pick ───

export interface Model {
  readonly cells: ReadonlyMap<string, Cell>;
  readonly order: readonly string[];
  readonly bg: { source: string | null };
  readonly skin: string | null;
  readonly terminal: string;
  /** the agent the agents list picked for fit (null: fit shows the first shown cell) */
  readonly picked: string | null;
  /** the cells docked in a view group (member -> group): drawn by the group, not as frames of their own (#1099) */
  readonly docked: ReadonlyMap<string, string>;
}

/** The model before any state: no cell, no skin, the `auto` terminal. */
export const EMPTY: Model = { cells: new Map(), order: [], bg: { source: null }, skin: null, terminal: "auto", picked: null, docked: new Map() };

/** The model a `state` reply gives; fit's pick is `picked` (a state reply does not change it). */
export const modelOf = (s: CanvasState, picked: string | null, docked: ReadonlyMap<string, string> = EMPTY.docked): Model => ({
  cells: new Map(s.cells.map((c) => [c.id, c])),
  order: s.order,
  bg: s.bg,
  skin: s.skin,
  terminal: s.terminal_renderer,
  picked,
  docked,
});

/** What an event of the canvas does: the next model, whether the page draws it, and the agent whose renderer mounts again. */
export interface Heard {
  model: Model;
  draw: boolean;
  /** the agent whose renderer the page mounts again in place (null: none) */
  remount: string | null;
}

/** The canvas's event `p` applied to `m` (`frame`, `redraw`, `drop`, `canvas`; any other is nothing). */
export function heard(m: Model, p: Record<string, unknown>): Heard {
  const none: Heard = { model: m, draw: false, remount: null };
  switch (p["type"]) {
    case "frame": {
      const c = cellOf(p["cell"]);
      if (c === null) return none;
      const cells = new Map(m.cells).set(c.id, c);
      const order = m.order.includes(c.id) ? m.order : [...m.order, c.id];
      return { model: { ...m, cells, order }, draw: true, remount: null };
    }
    case "redraw": {
      const id = p["id"];
      if (typeof id !== "string") return none;
      // a renderer that came after its frame was drawn: the frame is made again, now with it
      const c = m.cells.get(id);
      if (c !== undefined && !c.has_renderer) return { model: { ...m, cells: new Map(m.cells).set(id, { ...c, has_renderer: true }) }, draw: true, remount: null };
      return { model: m, draw: false, remount: id };
    }
    case "drop": {
      const id = p["id"];
      if (typeof id !== "string") return none;
      const cells = new Map(m.cells);
      cells.delete(id);
      return { model: { ...m, cells, order: m.order.filter((x) => x !== id), picked: m.picked === id ? null : m.picked }, draw: true, remount: null };
    }
    case "canvas": {
      const next: { -readonly [K in keyof Model]: Model[K] } = { ...m };
      if (Array.isArray(p["order"])) next.order = p["order"].filter((x): x is string => typeof x === "string");
      const bg = p["bg"];
      if (obj(bg)) {
        const s = bg["source"];
        next.bg = { source: typeof s === "string" ? s : null };
      }
      const skin = p["skin"];
      if (typeof skin === "string" || skin === null) next.skin = skin;
      if (typeof p["terminal_renderer"] === "string") next.terminal = p["terminal_renderer"];
      return { model: next, draw: true, remount: null };
    }
    default:
      return none;
  }
}

/** The agents list picked `id` for fit: the next model, drawn again when it changed and fit shows. */
export function fitPicked(m: Model, id: string, mode: ViewMode): { model: Model; draw: boolean } {
  if (m.picked === id) return { model: m, draw: false };
  return { model: { ...m, picked: id }, draw: mode === "fit" };
}

/** What a delete of `id` (Shift+✕, the head's menu) does: a locked cell is refused with the toast's
 *  text; otherwise the delete is sent, and a deleted guest that fit picked is picked no more. */
export function deleted(m: Model, id: string, mode: ViewMode): { refuse: string } | { model: Model; draw: boolean } {
  if (m.cells.get(id)?.delete_lock === true) return { refuse: `✕ ${id} is locked — unlock it to delete` };
  if (m.cells.has(id) || m.picked !== id) return { model: m, draw: false };
  return { model: { ...m, picked: null }, draw: mode === "fit" };
}

/** The cell viewed full (maximized and shown), if any: the first in the cells' own order. */
export const fullCell = (m: Model): Cell | undefined => [...m.cells.values()].find((c) => c.place.max && !c.place.hidden);

/** The agent the page shows: the one fit fills the pane with, else the cell viewed full, else the canvas. */
export const viewedOf = (m: Model, fitShown: string | null, canvas: string): string => fitShown ?? fullCell(m)?.id ?? canvas;

/** The cell Esc returns from full view (null: Esc does nothing): none in fit, with the action popup open, or while typing. */
export function escapes(m: Model, mode: ViewMode, popupOpen: boolean, typing: boolean): string | null {
  const full = fullCell(m);
  if (full === undefined || mode === "fit" || popupOpen || typing) return null;
  return full.id;
}

// ─── the frame's head ─────────────────────────────────────────────

/** A cell's title: its display name, else its id. */
export const titleOf = (c: Cell): string => (c.display_name !== "" ? c.display_name : c.id);

/** What a frame's head shows: the name (with ` · ` and the id beside it when they differ) and the lock. */
export function headOf(c: Cell): { name: string; id: string | null; locked: boolean; lock: string; lockTitle: string } {
  const title = titleOf(c);
  const locked = c.delete_lock;
  return {
    name: title === c.id ? title : `${title} · `,
    id: title === c.id ? null : c.id,
    locked,
    lock: locked ? "🔒" : "🔓",
    lockTitle: locked ? "unlock (allow delete)" : "lock (refuse delete)",
  };
}

/** An agent the list selected that is no cell of this canvas: drawn for fit only. */
export const guestOf = (id: string): Cell => ({ id, display_name: "", handler_module: "", has_renderer: true, delete_lock: false, place: { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false, pin: false } });

/** The key `id`'s renderer is mounted under: its own id for a cell, `guest:<id>` for a guest. */
export const keyOf = (m: Model, id: string): string => (m.cells.has(id) ? id : guestKey(id));

/** A drawn frame is made again: its key changed, its renderer came or went, or the name a name-only frame shows changed. */
export const remade = (was: Cell, wasKey: string, now: Cell, key: string): boolean =>
  wasKey !== key || was.has_renderer !== now.has_renderer || (!now.has_renderer && titleOf(was) !== titleOf(now));

// ─── the drawing ──────────────────────────────────────────────────

/** One frame as the plan draws it. */
export interface FrameView {
  id: string;
  cell: Cell;
  /** what its renderer is mounted under */
  key: string;
  rect: Rect | undefined;
  /** held at the screen's bottom (the column's pinned cell) */
  pinned: boolean;
  /** its pin chip is on (the cell's own `place.pin`) */
  pinOn: boolean;
  minimized: boolean;
  /** viewed full (not fit) */
  full: boolean;
  /** the max button's glyph: back from full, or to full */
  max: "⤡" | "⤢";
}

/** The head controls a frame shows pressed (`aria-pressed`), as the plan says: its pin chip on,
 * minimized, viewed full. The page's state of the frame, said where a test reads it (#921). */
export const pressedOf = (v: FrameView): readonly (readonly ["pin" | "min" | "max", boolean])[] => [
  ["pin", v.pinOn],
  ["min", v.minimized],
  ["max", v.full],
];

/** What `draw` puts on the page. */
export interface Plan {
  mode: ViewMode;
  layout: Layout;
  /** the cells as the column (col, nothing full) */
  column: boolean;
  /** the agent fit fills the pane with (null: not fit, or nothing to show) */
  fitId: string | null;
  /** the one agent drawn alone: fit's, or the cell viewed full */
  fullId: string | null;
  /** the frames, in the canvas's order (later on top) */
  frames: FrameView[];
  /** every cell's rect as drawn (the column's, or the free canvas's) */
  rects: Record<string, Rect>;
  /** the column's last cell's bottom, view coordinates (0 when not the column) */
  columnBottom: number;
  /** col as a dock (#1099): the cells drawn as the columns of one dock, in the canvas's order (null: not col, or a cell is viewed full) */
  dock: string[] | null;
  /** the cell held at the screen's bottom (the column only) */
  pinnedId: string | null;
  /** the canvas's class `full-view` (a cell viewed full, not fit) */
  fullView: boolean;
  /** the canvas's class `fit` */
  fit: boolean;
  /** the address's hash: `#<id>` of the cell viewed full, else "" */
  hash: string;
  /** the hint's name ("<name> · press Esc…"; null: hidden) */
  hint: string | null;
}

/** THE SWITCH POINT of the column view (#1099): col, nothing viewed full, is one dock of every shown cell
 *  (`dock_page.js`). `false` draws the old stacked column, as it was; it stays until the dock is green, then goes. */
export const COLUMNS_AS_DOCK = true;

/** The drawing of `m` in `mode`, the pane `pane` px (`columnsAsDock`: see [`COLUMNS_AS_DOCK`]). */
export function planOf(m: Model, mode: ViewMode, pane: { width: number; height: number }, columnsAsDock: boolean = COLUMNS_AS_DOCK): Plan {
  const ids = ordered(m.order, m.cells.keys());
  const cell = (id: string): Cell => m.cells.get(id)!;
  // a docked cell is drawn by its group (#1099), never as a frame of its own
  const shown = ids.filter((id) => cell(id).place.hidden !== true && !m.docked.has(id));
  // FIT (#905): the picked agent (else the first shown cell) alone, sized to the pane; no cell here: a guest. A docked pick is its group.
  const fitId = mode === "fit" ? fitTarget(m.picked === null ? null : (m.docked.get(m.picked) ?? m.picked), shown) : null;
  const known = new Map(m.cells);
  if (fitId !== null && !known.has(fitId)) known.set(fitId, guestOf(fitId));
  // VIEWED FULL: one maximized shown cell fills the page (not in fit)
  const fullId = fitId ?? (mode === "fit" ? null : (shown.find((id) => cell(id).place.max) ?? null));
  const members = fullId !== null ? [fullId] : shown;
  const layout: Layout = mode === "col" ? "column" : "free";
  const cols = layout === "column" && fullId === null;
  const asDock = cols && columnsAsDock;
  const column = cols && !asDock;
  const free: Record<string, Rect> = {};
  for (const id of ids) {
    const p = cell(id).place;
    free[id] = { x: p.x, y: p.y, width: p.w, height: p.h };
  }
  if (fitId !== null) free[fitId] = fitRect(pane.width, pane.height);
  const mins = new Set(shown.filter((id) => cell(id).place.min));
  let rects = free;
  let columnBottom = 0;
  if (column) {
    rects = stack(shown, free, mins);
    columnBottom = Object.entries(rects).reduce((b, [id, r]) => Math.max(b, r.y + (mins.has(id) ? 0 : r.height)), 0);
  }
  const pinnedId = column ? (shown.find((id) => cell(id).place.pin) ?? null) : null;
  const frames = (asDock ? [] : members).map((id): FrameView => {
    const c = known.get(id)!;
    return {
      id,
      cell: c,
      key: keyOf(m, id),
      rect: rects[id],
      pinned: id === pinnedId,
      pinOn: c.place.pin,
      minimized: fullId === null && mins.has(id),
      full: id === fullId && fitId === null,
      max: id === fullId ? "⤡" : "⤢",
    };
  });
  const viewedFull = fullId !== null && fitId === null;
  return {
    mode,
    layout,
    column,
    fitId,
    fullId,
    frames,
    rects,
    columnBottom,
    dock: asDock ? shown : null,
    pinnedId,
    fullView: viewedFull,
    fit: fitId !== null,
    hash: viewedFull ? `#${encodeURIComponent(fullId!)}` : "",
    hint: viewedFull ? titleOf(cell(fullId!)) : null,
  };
}

/** What a refit does: draw again (the mode shown changed with the width), refit fit's frame to the pane, or nothing. */
export function refitOf(modeShown: ViewMode | null, now: ViewMode, fitShown: boolean): "draw" | "fit" | "none" {
  if (modeShown !== null && now !== modeShown) return "draw";
  return fitShown ? "fit" : "none";
}

/** The view switch's buttons: the pressed one, whether the strip is offered (not under 768px), and the canvas's `data-view`. */
export function switchOf(chosen: ViewMode, width: number): { pressed: Record<ViewMode, boolean>; hidden: boolean; view: ViewMode } {
  const pressed = Object.fromEntries(VIEW_MODES.map((v) => [v, v === chosen])) as Record<ViewMode, boolean>;
  return { pressed, hidden: layoutFor(width) === "column", view: effectiveMode(chosen, width) };
}

/** The sidebar is hidden until mounted, and under 768px (the canvas edge to edge). */
export const sideHidden = (mounted: boolean, width: number): boolean => !mounted || layoutFor(width) === "column";

// ─── the camera ───────────────────────────────────────────────────

export const ZOOM_MIN = 0.1;
export const ZOOM_MAX = 5;
export const ZOOM_LERP = 0.72;
/** the column's gutter: flat, edge to edge (owner 2026-10-12) */
export const MOBILE_GUTTER = 0;

/** The zoom a wheel turn of `deltaY` aims at from `target`: 5% a notch, within ZOOM_MIN..ZOOM_MAX, snapped to 1 near or across it. */
export function wheelZoom(target: number, deltaY: number): number {
  const factor = deltaY > 0 ? 0.95 : 1.05;
  const next = Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, target * factor));
  return Math.abs(next - 1) < 0.02 || (target - 1) * (next - 1) < 0 ? 1 : next;
}

/** One animation step of the zoom from `z` toward `target` (the target itself once within 0.0005). */
export function zoomStep(z: number, target: number): number {
  const next = z + (target - z) * ZOOM_LERP;
  return Math.abs(target - next) < 0.0005 ? target : next;
}

/** The column's camera: the column centred at the zoom `columnZoom` gives, and `oy` clamped so the
 *  column's top and bottom (above the pinned cell, `pinnedHeight` tall; null: none) stay reachable. */
export function columnCamera(pane: { width: number; height: number }, oy: number, wide: boolean, pinnedHeight: number | null, columnBottom: number): Camera {
  const z = columnZoom(pane.width, COLUMN.width, MOBILE_GUTTER, wide);
  const ox = pane.width / 2 - (COLUMN.x + COLUMN.width / 2) * z;
  const pinH = pinnedHeight !== null ? Math.min(pinnedHeight, pane.height * 0.5) * z + 16 : 0;
  const low = Math.min(0, pane.height - pinH - (columnBottom + COLUMN.gap) * z);
  return { z, ox, oy: Math.max(low, Math.min(0, oy)) };
}

/** The pinned cell's box, against the camera: full width less 8px a side, on the screen's bottom, at screen scale, half the screen at most. */
export function pinnedBox(height: number | undefined, pane: { width: number; height: number }, view: Camera): { scale: number; left: number; top: number; width: number; height: number } {
  const h = Math.min(height ?? 320, pane.height * 0.5);
  return { scale: 1 / view.z, left: (8 - view.ox) / view.z, top: (pane.height - h - 8 - view.oy) / view.z, width: pane.width - 16, height: h };
}

/** The camera when the layout goes from `prev` to `next`: col keeps what spatial held (`before`) and
 *  starts at its top; leaving col gives it back. `zoom` is the zoom the wheel aims at from then (null: unchanged). */
export function layoutCamera(prev: Layout | null, next: Layout, view: Camera, before: Camera | null): { view: Camera; before: Camera | null; zoom: number | null } {
  if (next === prev) return { view, before, zoom: null };
  if (next === "column") return { view: { ...view, oy: 0 }, before: { ...view }, zoom: null };
  if (prev === "column") {
    const back = cameraAfterCol(before);
    return { view: back, before: null, zoom: back.z };
  }
  return { view, before, zoom: null };
}

/** The camera that centres `r` in the pane at zoom `z`. */
export const centreOn = (r: Rect, pane: { width: number; height: number }, z: number): { ox: number; oy: number } => ({
  ox: pane.width / 2 - (r.x + r.width / 2) * z,
  oy: pane.height / 2 - (r.y + r.height / 2) * z,
});

/** A resized frame's box as the canvas keeps it: in the column the cell keeps its own x, y, w and takes the new h. */
export function keptBox(layout: Layout | null, place: Place | undefined, b: Box): Box {
  if (layout !== "column" || place === undefined) return b;
  return { x: place.x, y: place.y, w: place.w, h: b.h };
}

/** The order after a column reorder drops `id` with its top at `top` (null: the same order). */
export function reordered(m: Model, drawn: Readonly<Record<string, Rect>>, id: string, top: number): string[] | null {
  const now = ordered(m.order, m.cells.keys());
  const next = reorder(now, drawn, id, top);
  return next.join("\n") === now.join("\n") ? null : next;
}

/** The head menu's top-left: at the click, kept 4px inside the window. */
export const menuAt = (x: number, y: number, menu: { width: number; height: number }, win: { width: number; height: number }): { left: number; top: number } => ({
  left: Math.max(0, Math.min(x, win.width - menu.width - 4)),
  top: Math.max(0, Math.min(y, win.height - menu.height - 4)),
});

// ─── the agents list (bus topic `sidebar`) ────────────────────────

/** What the list was last told when fit had nothing to show. */
export const NOTHING = "\u0000";

/** What the list is told fit shows when fit was not picked from it: `selected` (null: nothing to say) and
 *  what it was told since. `fitShown` is the id fit fills the pane with (null: fit draws no frame). */
export function listTold(m: Model, fitShown: string | null, fit: boolean, told: string): { selected: string | null; told: string } {
  if (m.picked !== null) return { selected: null, told };
  // fit has nothing to show (a canvas with no cell): the list selects its first agent
  if (fitShown === null) return fit && told !== NOTHING ? { selected: "", told: NOTHING } : { selected: null, told };
  if (fitShown === "" || fitShown === told) return { selected: null, told };
  return { selected: fitShown, told: fitShown };
}

// ─── revealing an agent (the file tree's moveTo / view) ───────────

export type Reveal =
  | { kind: "none" }
  /** fit: the agent is picked */
  | { kind: "pick"; id: string }
  /** the camera centres the cell (shown first when hidden) */
  | { kind: "centre"; id: string; show: boolean; rect: Rect }
  /** the cell is viewed full (shown first when hidden; maximized unless it is) */
  | { kind: "full"; id: string; show: boolean; max: boolean };

/** The tree's `moveTo(id)`: fit picks it; elsewhere the camera centres its drawn rect (its own when not drawn). */
export function moveToOf(m: Model, mode: ViewMode, id: string, drawn: Readonly<Record<string, Rect>>): Reveal {
  if (mode === "fit") return { kind: "pick", id };
  // a docked agent is shown by its group
  id = m.docked.get(id) ?? id;
  const c = m.cells.get(id);
  if (c === undefined) return { kind: "none" };
  return { kind: "centre", id, show: c.place.hidden, rect: drawn[id] ?? { x: c.place.x, y: c.place.y, width: c.place.w, height: c.place.h } };
}

/** The tree's `view(id, focus)`: a focus or fit is `moveTo`; otherwise the cell is viewed full. */
export function viewOf(m: Model, mode: ViewMode, id: string, focus: boolean, drawn: Readonly<Record<string, Rect>>): Reveal {
  if (focus || mode === "fit") return moveToOf(m, mode, id, drawn);
  const c = m.cells.get(id);
  if (c === undefined) return { kind: "none" };
  return { kind: "full", id, show: c.place.hidden, max: !c.place.max };
}

// ─── making agents (the action popup, a drop) ─────────────────────

/** The file agent a dropped project file or folder becomes: the presets' `file` record
 *  (its bridge and its line there), with the view, path and name the drop says. */
export const fileRecord = (preset: Record<string, unknown>, kind: "file" | "dir", path: string): Record<string, unknown> => ({
  ...preset,
  view: kind === "dir" ? "folder" : "file",
  path: path === "" ? "." : path,
  display_name: path === "" ? "project" : nameOf(path),
});

/** The slot a dropped item takes around the drop point (#134): the largest cell the tree opens. */
export const DROP_SLOT = { width: 520, height: 560 } as const;

/** No presets: nothing to make. */
export const NO_PRESETS = "✕ the canvas gave no presets: nothing to make";

/** A made frame's `meta`: at world point `w`, rounded, `size` big. */
export const placeAt = (w: { x: number; y: number }, size: { w: number; h: number }): Box => ({ x: Math.round(w.x), y: Math.round(w.y), w: size.w, h: size.h });

/** What a pick makes: the canvas call and the argv the terminal starts with (null: none to start);
 *  a refusal's toast; or `mcp` (the endpoint is asked first, `mcpMake`). */
export type Make = { payload: Record<string, unknown>; argv: string[] | null } | { refuse: string } | { kind: "mcp" };

/** The pick `p` at world point `w`, with the presets' records. */
export function makeOf(p: Pick, w: { x: number; y: number }, records: Presets["records"]): Make {
  if (p.kind === "bundle") return { payload: { type: "spawn", bundle: p.starter, meta: placeAt(w, { w: 480, h: 360 }) }, argv: null };
  if (p.kind === "mcp") return { kind: "mcp" };
  if (records === undefined) return { refuse: NO_PRESETS };
  if (p.kind === "terminal") return { payload: { type: "create", record: { ...records.terminal }, meta: placeAt(w, { w: 480, h: 320 }) }, argv: [] };
  // a CODING AGENT: the human's own program in a terminal (its exec agent runs EXACTLY that line)
  if (p.kind === "coding") return { payload: { type: "create", record: { ...records.terminal, display_name: p.name, allowed: [exactLine([p.path])] }, meta: placeAt(w, { w: 760, h: 480 }) }, argv: [p.path] };
  return { payload: { type: "create", record: { ...fileRecord(records.file, "dir", ""), display_name: "file tree" }, meta: placeAt(w, { w: 360, h: 560 }) }, argv: null };
}

/** The MCP connector the answers make (null: no endpoint, nothing made); an empty key is none. */
export function mcpMake(url: string | null | undefined, key: string | null | undefined): Record<string, unknown> | null {
  const u = url?.trim();
  if (u === undefined || u === "") return null;
  const k = key?.trim();
  return { type: "add_mcp", url: u, ...(k ? { key: k } : {}) };
}

/** One step of a drop, in order. */
export type DropStep =
  /** an agent of this canvas moved to the drop (shown first when hidden) */
  | { kind: "move"; id: string; show: boolean; box: Box }
  /** a toast, and the next step */
  | { kind: "say"; text: string }
  /** a file agent made at the drop */
  | { kind: "make"; payload: Record<string, unknown> }
  /** a toast, and no more steps */
  | { kind: "stop"; text: string };

/** The steps of a landing (a drop, the list's open button), asking the canvas for its presets
 * only when something lands: a message that opens nothing costs no call. */
export async function landSteps(
  m: Model,
  plan: ReadonlyArray<{ item: DragItem; x: number; y: number }>,
  presets: () => Promise<Presets | null>,
): Promise<DropStep[]> {
  if (plan.length === 0) return [];
  return dropSteps(m, plan, (await presets())?.records);
}

/** The steps a drop takes: each planned item where `dropPlan` put it. */
export function dropSteps(m: Model, plan: ReadonlyArray<{ item: DragItem; x: number; y: number }>, records: Presets["records"]): DropStep[] {
  const out: DropStep[] = [];
  for (const { item: it, x, y } of plan) {
    if (it.kind === "agent") {
      const c = m.cells.get(it.id);
      if (c === undefined) out.push({ kind: "say", text: `${it.id} is not on this canvas` });
      else out.push({ kind: "move", id: it.id, show: c.place.hidden, box: { x, y, w: c.place.w, h: c.place.h } });
      continue;
    }
    if (records === undefined) {
      out.push({ kind: "stop", text: NO_PRESETS });
      return out;
    }
    out.push({ kind: "make", payload: { type: "create", record: fileRecord(records.file, it.kind, it.path), meta: { x: Math.round(x), y: Math.round(y), w: DROP_SLOT.width, h: DROP_SLOT.height } } });
  }
  return out;
}
