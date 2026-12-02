// WHERE THE CELLS SIT, as this tab draws them. The canvas's state (in `user/memory`,
// the canvas agent's own) holds each cell's x/y/w/h and the cell order; the page
// keeps nothing of its own. A tab narrower than 768px draws the cells as ONE
// column in the canvas's order, each at the column's width — a drawing of the
// state, never written back. Pure: no DOM, no socket.

/** How the tab lays the cells out: the free canvas, or one column. */
export type Layout = "free" | "column";

/** A tab narrower than this draws the column (the common 768px breakpoint). */
export const MOBILE_MAX_WIDTH = 768;
/** The mobile column, in view coordinates: the first cell's top at `top`, then
 *  `gap` between cells — exactly each cell's head (32px): flat, no holes. */
export const COLUMN = { x: 0, width: 400, top: 32, gap: 32 } as const;

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The layout a tab `width` px wide draws. */
export const layoutFor = (width: number): Layout => (width < MOBILE_MAX_WIDTH ? "column" : "free");

/** The ids in the canvas's order: `order` first (those that are cells), then the rest by id. */
export function ordered(order: readonly string[], ids: Iterable<string>): string[] {
  const all = new Set(ids);
  const out = order.filter((id) => all.has(id));
  const seen = new Set(out);
  return [...out, ...[...all].filter((id) => !seen.has(id)).sort()];
}

/** COLUMN: the cells as ONE column in `order`, each at the column's x and full width,
 *  `gap` apart, heights kept. A `minimized` cell is its head alone. */
export function stack(order: readonly string[], rects: Readonly<Record<string, Rect>>, minimized: ReadonlySet<string> = new Set()): Record<string, Rect> {
  const out: Record<string, Rect> = {};
  let y: number = COLUMN.top;
  for (const id of order) {
    const r = rects[id];
    if (r === undefined) continue;
    out[id] = { x: COLUMN.x, y, width: COLUMN.width, height: r.height };
    y += (minimized.has(id) ? 0 : r.height) + COLUMN.gap;
  }
  return out;
}

/** COLUMN REORDER: the order after cell `id` (drawn at `column`) is dropped with its
 *  top at `top` — it takes the slot its centre is over. The same order when nothing moves. */
export function reorder(order: readonly string[], column: Readonly<Record<string, Rect>>, id: string, top: number): string[] {
  const me = column[id];
  if (me === undefined) return [...order];
  const mid = top + me.height / 2;
  const others = order.filter((k) => k !== id && column[k] !== undefined);
  const at = others.findIndex((k) => mid < column[k]!.y + column[k]!.height / 2);
  const next = [...others];
  next.splice(at < 0 ? next.length : at, 0, id);
  // the ids the column does not draw (hidden) keep their places at the end
  for (const k of order) if (!next.includes(k)) next.push(k);
  return next;
}
