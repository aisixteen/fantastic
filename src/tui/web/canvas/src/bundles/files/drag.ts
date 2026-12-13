
// THE TREE'S DRAG (#134, #135): what a dragged row carries, how rows are marked
// together, and where the canvas puts what it is given. Pure: no DOM, no kernel.

/** The MIME type a tree drag carries: JSON `{items: DragItem[]}`. */
export const DRAG_MIME = "application/x-fantastic-tree";

/** One thing dragged out of the tree: an agent (by id), or a project file or folder (by path). */
export type DragItem = { kind: "agent"; id: string } | { kind: "file" | "dir"; path: string };

export function encodeDrag(items: readonly DragItem[]): string {
  return JSON.stringify({ items });
}

/** What the agents list's open button asks this page's canvas to open (`agents_renderer.js`:
 * `{type: "open_file" | "open_dir", path}`, the same "open on the canvas" its drag out of the
 * panel sends): that one file or folder, or none when `msg` is no such ask or came from another
 * tab (`remote`). */
export function openedItems(msg: unknown, remote: boolean): DragItem[] {
  const o = (msg ?? {}) as Record<string, unknown>;
  const path = o["path"];
  if (remote || typeof path !== "string" || path === "") return [];
  if (o["type"] === "open_file") return [{ kind: "file", path }];
  if (o["type"] === "open_dir") return [{ kind: "dir", path }];
  return [];
}

/** The items of a tree drag, or why the payload is not one (never a partial list). */
export function decodeDrag(text: string): { items: DragItem[] } | { error: string } {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return { error: "not a file tree drag: the payload is not JSON" };
  }
  const list = (raw as { items?: unknown } | null)?.items;
  if (!Array.isArray(list)) return { error: "not a file tree drag: no items" };
  const items: DragItem[] = [];
  for (const it of list) {
    const o = (it ?? {}) as Record<string, unknown>;
    if (o["kind"] === "agent" && typeof o["id"] === "string" && o["id"] !== "") items.push({ kind: "agent", id: o["id"] });
    else if ((o["kind"] === "file" || o["kind"] === "dir") && typeof o["path"] === "string") items.push({ kind: o["kind"], path: o["path"] });
    else return { error: `not a file tree item: ${JSON.stringify(it)}` };
  }
  return { items };
}

// ─── SEVERAL ROWS AT ONCE ───────────────────────────────────────────────────

/** The keys from `anchor` to `to`, both included, in `order` (the rows as shown). `to` alone when either is not there. */
export function rangeOf(order: readonly string[], anchor: string, to: string): string[] {
  const a = order.indexOf(anchor);
  const b = order.indexOf(to);
  if (a < 0 || b < 0) return [to];
  const [lo, hi] = a < b ? [a, b] : [b, a];
  return order.slice(lo, hi + 1);
}

/** The marks with `key` toggled: in when it is not, out when it is. Order kept. */
export function toggled(marks: readonly string[], key: string): string[] {
  return marks.includes(key) ? marks.filter((m) => m !== key) : [...marks, key];
}

// ─── WHERE THE CANVAS PUTS WHAT IS DROPPED ──────────────────────────────────

/**
 * Where `n` cells of one size go around a drop point, as their top-left corners:
 * a grid of ceil(√n) columns, row by row, centred on the point. Deterministic, and
 * no two slots overlap (the slot is the cell's size plus the gap).
 */
export function layoutAround(at: { x: number; y: number }, n: number, slot: { width: number; height: number }, gap = 24): Array<{ x: number; y: number }> {
  if (n <= 0) return [];
  const cols = Math.ceil(Math.sqrt(n));
  const rows = Math.ceil(n / cols);
  const gridW = cols * slot.width + (cols - 1) * gap;
  const gridH = rows * slot.height + (rows - 1) * gap;
  const x0 = Math.round(at.x - gridW / 2);
  const y0 = Math.round(at.y - gridH / 2);
  return Array.from({ length: n }, (_, i) => ({
    x: x0 + (i % cols) * (slot.width + gap),
    y: y0 + Math.floor(i / cols) * (slot.height + gap),
  }));
}

// ─── WHERE A DROP IS, IN THE CANVAS'S WORLD ─────────────────────────────────

/** The canvas's view: its zoom and the world's pan, in screen pixels. */
export interface ViewPose {
  z: number;
  ox: number;
  oy: number;
}

/**
 * The world point under a screen point, for a canvas whose top-left corner is `rect`
 * and whose world is zoomed `view.z` and panned `(view.ox, view.oy)`. The inverse of
 * the world's transform, so a drop lands at its point at any zoom.
 */
export function worldAt(clientX: number, clientY: number, rect: { left: number; top: number }, view: ViewPose): { x: number; y: number } {
  return {
    x: (clientX - rect.left - view.ox) / view.z,
    y: (clientY - rect.top - view.oy) / view.z,
  };
}

/**
 * The middle of a canvas's box, in client coordinates. The canvas's box is what is left
 * of the viewport beside the file tree (#148), so its middle is not the viewport's.
 */
export function boxCentre(rect: { left: number; top: number; width: number; height: number }): { x: number; y: number } {
  return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
}

/**
 * The view zoomed to `z` about `anchor`, a point in the canvas's own box (its top-left
 * corner is the origin, as the world's offset is): the world point under the anchor stays under it.
 */
export function zoomAbout(view: ViewPose, anchor: { x: number; y: number }, z: number): ViewPose {
  const ratio = z / view.z;
  return { z, ox: anchor.x - (anchor.x - view.ox) * ratio, oy: anchor.y - (anchor.y - view.oy) * ratio };
}

/**
 * Where a drop of `items` at a screen point lands: one spot (the top-left corner of
 * its box, in world coordinates) per item, in the grid `layoutAround` gives, centred
 * on the drop point. The canvas's drop and the tests read it the same way, whatever
 * the drag came from (the tree cell or the sidebar).
 */
export function dropPlan(
  items: readonly DragItem[],
  clientX: number,
  clientY: number,
  rect: { left: number; top: number },
  view: ViewPose,
  slot: { width: number; height: number },
): Array<{ item: DragItem; x: number; y: number }> {
  const spots = layoutAround(worldAt(clientX, clientY, rect, view), items.length, slot);
  return items.map((item, i) => ({ item, x: spots[i]!.x, y: spots[i]!.y }));
}
