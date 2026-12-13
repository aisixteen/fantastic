// WHERE THE CELLS SIT, as this tab draws them. The canvas's state (in `user/memory`,
// the canvas agent's own) holds each cell's x/y/w/h and the cell order; the page
// keeps nothing of its own. A tab narrower than 768px draws the column view
// (one dock of every cell, `dock_page.js`) — a drawing of the state, never written back. Pure: no DOM, no socket.

/** How the tab lays the cells out: the free canvas, or one column. */
export type Layout = "free" | "column";

/** A tab narrower than this draws the column (the common 768px breakpoint). */
export const MOBILE_MAX_WIDTH = 768;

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
