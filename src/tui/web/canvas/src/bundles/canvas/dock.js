// THE DOCK MODEL (#1099): which agents a view group shows and where, as pure functions. No DOM,
// no socket. The tree names agent ids only; a group's `layout` is one:
//
//   leaf  {kind: "leaf", id}                        one agent's own view
//   tabs  {kind: "tabs", active, items}             one item shown at a time (`active` is an index)
//   split {kind: "split", dir, sizes, items}        items together: dir "row" (side by side) or
//                                                   "col" (one above the other); sizes sum to 1
//
// `view_group` (Rust, `layout.rs`) holds the same shapes and rules for its two verbs; the page uses
// these to draw, to resize and to say where a drop lands. Every function returns a new tree.

/** The zones of a drop on a rectangle: the centre is a tab, an edge a split on that side. */
export const ZONES = ["center", "left", "right", "top", "bottom"];

/** The share of each side that is an edge strip. */
export const EDGE = 0.25;

/** The smallest share a split part keeps when resized. */
export const MIN_SIZE = 0.05;

export const leaf = (id) => ({ kind: "leaf", id });

/** The zone of `rect` ({x, y, width, height}) that point `p` ({x, y}) is in (null: outside it). */
export function dropZone(rect, p) {
  if (rect.width <= 0 || rect.height <= 0) return null;
  const fx = (p.x - rect.x) / rect.width;
  const fy = (p.y - rect.y) / rect.height;
  if (fx < 0 || fx > 1 || fy < 0 || fy > 1) return null;
  if (fx >= EDGE && fx <= 1 - EDGE && fy >= EDGE && fy <= 1 - EDGE) return "center";
  const d = { left: fx, right: 1 - fx, top: fy, bottom: 1 - fy };
  return Object.keys(d).reduce((a, b) => (d[b] < d[a] ? b : a));
}

/** The part of `rect` a drop at `zone` would take: the whole of it for a tab, a half for a split. */
export function zoneRect(rect, zone) {
  const { x, y, width: w, height: h } = rect;
  if (zone === "left") return { x, y, width: w / 2, height: h };
  if (zone === "right") return { x: x + w / 2, y, width: w / 2, height: h };
  if (zone === "top") return { x, y, width: w, height: h / 2 };
  if (zone === "bottom") return { x, y: y + h / 2, width: w, height: h / 2 };
  return { x, y, width: w, height: h };
}

/** Every agent the tree names, in order. */
export function members(t) {
  if (t === null || t === undefined) return [];
  return t.kind === "leaf" ? [t.id] : t.items.flatMap(members);
}

const has = (t, id) => members(t).includes(id);

/** The tree in its one form (null: nothing is left). An agent named twice keeps its first place,
 *  one not in `alive` (when given) is dropped, an empty part is gone, a part of one item is that
 *  item, tabs in tabs and splits of one direction in each other merge, a split's sizes sum to 1,
 *  the active tab is a valid index. Anything that is no node is dropped. */
export function normalize(t, alive) {
  return norm(t, new Set(), alive);
}

function norm(n, seen, alive) {
  if (n === null || typeof n !== "object") return null;
  if (n.kind === "leaf") {
    if (typeof n.id !== "string" || n.id === "" || seen.has(n.id) || (alive !== undefined && !alive.has(n.id))) return null;
    seen.add(n.id);
    return leaf(n.id);
  }
  if ((n.kind !== "tabs" && n.kind !== "split") || !Array.isArray(n.items)) return null;
  if (n.kind === "tabs") {
    const items = [];
    let at = 0;
    n.items.forEach((c, i) => {
      const k = norm(c, seen, alive);
      if (k === null) return;
      if (i === n.active) at = items.length;
      if (k.kind === "tabs") {
        if (i === n.active) at = items.length + k.active;
        items.push(...k.items);
      } else items.push(k);
    });
    if (items.length < 2) return items[0] ?? null;
    return { kind: "tabs", active: Math.min(Math.max(at, 0), items.length - 1), items };
  }
  const dir = n.dir === "col" ? "col" : "row";
  const parts = [];
  n.items.forEach((c, i) => {
    const k = norm(c, seen, alive);
    if (k === null) return;
    const s = Array.isArray(n.sizes) && Number.isFinite(n.sizes[i]) && n.sizes[i] > 0 ? n.sizes[i] : 1;
    if (k.kind === "split" && k.dir === dir) k.items.forEach((x, j) => parts.push([s * k.sizes[j], x]));
    else parts.push([s, k]);
  });
  if (parts.length < 2) return parts[0]?.[1] ?? null;
  const total = parts.reduce((a, [s]) => a + s, 0);
  return { kind: "split", dir, sizes: parts.map(([s]) => s / total), items: parts.map(([, x]) => x) };
}

/** The tree without agent `id` (null: it was the last). The tab that was shown stays shown, else its neighbour. */
export function remove(t, id) {
  return normalize(prune(t, id));
}

function prune(n, id) {
  if (n === null || n === undefined) return null;
  if (n.kind === "leaf") return n.id === id ? null : n;
  const items = [];
  const sizes = [];
  let active = n.active;
  n.items.forEach((c, i) => {
    const k = prune(c, id);
    if (k !== null) {
      items.push(k);
      if (n.kind === "split") sizes.push(n.sizes?.[i] ?? 1);
    } else if (n.kind === "tabs" && i < n.active) active -= 1;
  });
  if (n.kind === "tabs") return { kind: "tabs", active: Math.min(active, items.length - 1), items };
  return { ...n, sizes, items };
}

/** The tree with agent `id` shown: every tabs on the way to it selects it. */
export function select(t, id) {
  if (t === null || t === undefined || t.kind === "leaf") return t;
  const items = t.items.map((c) => select(c, id));
  if (t.kind === "split") return { ...t, items };
  const at = t.items.findIndex((c) => has(c, id));
  return { ...t, active: at < 0 ? t.active : at, items };
}

/** Are `a` and `b` two items of one tabs? */
function sharesTabs(t, a, b) {
  if (t.kind === "leaf") return false;
  if (t.kind === "tabs") {
    const ids = t.items.filter((c) => c.kind === "leaf").map((c) => c.id);
    if (ids.includes(a) && ids.includes(b)) return true;
  }
  return t.items.some((c) => sharesTabs(c, a, b));
}

function put(n, target, zone, id) {
  if (n.kind === "leaf") {
    if (n.id !== target) return n;
    if (zone === "center") return { kind: "tabs", active: 1, items: [n, leaf(id)] };
    const first = zone === "left" || zone === "top";
    return { kind: "split", dir: zone === "left" || zone === "right" ? "row" : "col", sizes: [0.5, 0.5], items: first ? [leaf(id), n] : [n, leaf(id)] };
  }
  if (n.kind === "tabs" && zone === "center") {
    const at = n.items.findIndex((c) => c.kind === "leaf" && c.id === target);
    if (at >= 0) {
      const items = [...n.items];
      items.splice(at + 1, 0, leaf(id));
      return { ...n, active: at + 1, items };
    }
  }
  return { ...n, items: n.items.map((c) => put(c, target, zone, id)) };
}

/** `id` dropped on `target` at `zone`: it leaves wherever it was and the result is in its one
 *  form, with `id` shown. An agent already among the target's tabs is only shown. The tree
 *  unchanged when `target` is not in it, or is `id`. */
export function insert(t, target, zone, id) {
  if (t === null || t === undefined || target === id || !has(t, target)) return t;
  if (zone === "center" && sharesTabs(t, target, id)) return select(t, id);
  const base = remove(t, id);
  if (base === null) return t;
  return select(normalize(put(base, target, zone, id)), id);
}

/** The tree with the split at `path` (the item indexes from the root) moving the boundary after
 *  its item `i` by `delta` (a share of the split): no part goes under MIN_SIZE. Unchanged when
 *  `path` is no split. */
export function resize(t, path, i, delta) {
  if (t === null || t === undefined || t.kind === "leaf") return t;
  if (path.length > 0) {
    const [head, ...rest] = path;
    const items = t.items.map((c, k) => (k === head ? resize(c, rest, i, delta) : c));
    return { ...t, items };
  }
  if (t.kind !== "split" || i < 0 || i >= t.items.length - 1) return t;
  const sizes = [...t.sizes];
  const d = Math.max(-(sizes[i] - MIN_SIZE), Math.min(sizes[i + 1] - MIN_SIZE, delta));
  sizes[i] += d;
  sizes[i + 1] -= d;
  return { ...t, sizes };
}

/** The tree with tab `index` of the tabs at `path` shown. */
export function show(t, path, index) {
  if (t === null || t === undefined || t.kind === "leaf") return t;
  if (path.length > 0) return { ...t, items: t.items.map((c, k) => (k === path[0] ? show(c, path.slice(1), index) : c)) };
  return t.kind === "tabs" && index >= 0 && index < t.items.length ? { ...t, active: index } : t;
}
