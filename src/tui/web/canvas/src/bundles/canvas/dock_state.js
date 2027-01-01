// THE DOCK'S PAGE STATE (#1099): what the canvas decides about view groups, as pure functions.
// Inputs (the groups' layouts, the cells, a drag's point and the targets under it) go in; display
// state and the steps to send come out. No DOM, no socket: `dock_page.js` reads the page, calls
// these and binds what they return.

import { dropZone, insert, leaf, members, normalize } from "./dock.js";

/** A press at `from` became a drag: asked with each later event of the pointer, true from the first one more than 5 px off it. */
export function dragFrom(from) {
  let on = false;
  return (e) => (on = on || Math.hypot(e.clientX - from.clientX, e.clientY - from.clientY) > 5);
}

/** The drag of agent `id` from the press `from` over the targets of `dnd`: `over(e)` shows the zone under the pointer, `hit(e)` is
 *  where it is let go; both are nothing while the press has not become a drag. */
export function dragOver(from, dnd, id) {
  const far = dragFrom(from);
  return {
    over: (e) => (far(e) ? dnd.over(e.clientX, e.clientY, id) : null),
    hit: (e) => (far(e) ? dnd.hit(e.clientX, e.clientY, id) : null),
  };
}

/** The bundle a view group runs. */
export const GROUP = "view_group.tools";

/** Is `cell` a view group? */
export const isGroup = (cell) => cell !== undefined && cell !== null && cell.handler_module === GROUP;

/** The book of layouts with group `id`'s tree `tree` (null: the group is gone). */
export function bookWith(book, id, tree) {
  const next = new Map(book);
  if (tree === null) next.delete(id);
  else next.set(id, tree);
  return next;
}

/** The groups that really group (two members or more) and are cells: member -> group. A group
 *  with one member left shows nothing of its own: that member's cell stays drawn. */
export function dockedOf(book, cells) {
  const out = new Map();
  for (const [group, tree] of book) {
    const ids = members(tree);
    if (!cells.has(group) || ids.length < 2) continue;
    for (const id of ids) if (cells.has(id)) out.set(id, group);
  }
  return out;
}

/** The group `id` is docked in (null: none). */
export function groupOf(docked, id) {
  return docked.get(id) ?? null;
}

/** The agent whose frame shows `id`: its group, or itself. */
export const shownAs = (docked, id) => docked.get(id) ?? id;

/** The agents list's marks: `{member: group}`. */
export const marksOf = (docked) => Object.fromEntries(docked);


/** The layouts to write because a member is no cell any more: `[group, tree]`, the tree as
 *  `normalize` leaves it (null: nothing left). Only once the cells are known. */
export function swept(book, cells) {
  if (cells.size === 0) return [];
  const alive = new Set(cells.keys());
  const out = [];
  for (const [group, tree] of book) {
    if (!cells.has(group)) continue;
    const kept = normalize(tree, alive);
    if (JSON.stringify(kept) !== JSON.stringify(tree)) out.push([group, kept]);
  }
  return out;
}

/** What a group's view asks of its page, where a layout that names no cell of `cells()` is not drawn: such a group
 *  is on its way out, its last name kept only for its canvas to delete it (`track` in dock_vm.js), and a
 *  deleted agent has no view to ask for. */
export const ofCells = (backend, cells) => ({ ...backend, onLayout: (f) => backend.onLayout((t) => members(t).some((id) => cells().has(id)) && f(t)) });

const area = (r) => r.width * r.height;
const inside = (r, p) => p.x >= r.x && p.x <= r.x + r.width && p.y >= r.y && p.y <= r.y + r.height;

/** The target under point `p` among `cands` (`{id, rect}`): the smallest one holding it, never
 *  `skip` itself; with its zone. Null: none. */
export function pickTarget(cands, p, skip) {
  let best = null;
  for (const c of cands) {
    if (c.id === skip || c.rect.width <= 0 || c.rect.height <= 0 || !inside(c.rect, p)) continue;
    if (best === null || area(c.rect) < area(best.rect)) best = c;
  }
  const zone = best === null ? null : dropZone(best.rect, p);
  return best === null || zone === null ? null : { id: best.id, rect: best.rect, zone };
}

/** The steps of a drop of agent `id` onto agent `target` at `zone`, in order:
 *  `{kind: "say", text}`, `{kind: "undock", group, id}`, `{kind: "dock", group, id, target, zone}`,
 *  `{kind: "create", payload, layout}` (a new group at the target's place, made from `record`:
 *  the canvas's `group` preset; none, and no group is made). */
export function dropSteps(docked, cells, id, target, zone, record) {
  if (id === target) return [];
  const a = cells.get(id);
  const b = cells.get(target);
  if (a === undefined || b === undefined) return [{ kind: "say", text: `✕ ${a === undefined ? id : target} is not on this canvas` }];
  if (isGroup(a) || isGroup(b)) return [{ kind: "say", text: "✕ a view group is not docked into another" }];
  const from = groupOf(docked, id);
  const into = groupOf(docked, target);
  const out = from !== null && from !== into ? [{ kind: "undock", group: from, id }] : [];
  if (into !== null) return [...out, { kind: "dock", group: into, id, target, zone }];
  const layout = insert(leaf(target), target, zone, id);
  const meta = { x: b.place.x, y: b.place.y, w: b.place.w, h: b.place.h };
  if (record === undefined || record === null) return [...out, { kind: "say", text: "✕ the canvas names no view group preset" }];
  return [...out, { kind: "create", payload: { type: "create", record: { ...record, layout }, meta }, layout }];
}

/** The steps of dragging member `id` out onto empty canvas at the screen point `at`: it leaves its
 *  group, then its own cell lands there. */
export const outSteps = (docked, id, at) => {
  const group = groupOf(docked, id);
  return group === null ? [] : [{ kind: "undock", group, id }, { kind: "land", id, x: at.x, y: at.y }];
};

/** The agent a tree drag carries when it carries one agent and nothing else (null: it carries more). */
export function onlyAgent(items) {
  return items.length === 1 && items[0].kind === "agent" ? items[0].id : null;
}

/** The steps that take every member among a tree drag's `items` out of its group (the drop on empty canvas follows). */
export const releaseSteps = (docked, items) =>
  items.filter((it) => it.kind === "agent" && docked.has(it.id)).map((it) => ({ kind: "undock", group: docked.get(it.id), id: it.id }));

// ─── THE COLUMN VIEW (col) AS A DOCK ──────────────────────────────

/** The column view's tree: every shown cell one under another (a split col, in the canvas's order), the
 *  tree the browser kept (tabs, two side by side) where it still holds. `saved` is any tree (null:
 *  none); cells it does not name come at the end, cells it names that are not shown go. */
export function columnsOf(saved, ids) {
  const alive = new Set(ids);
  const kept = normalize(saved ?? null, alive);
  const have = new Set(members(kept));
  const fresh = ids.filter((id) => !have.has(id)).map(leaf);
  if (kept === null) return normalize({ kind: "split", dir: "col", sizes: [], items: fresh });
  if (fresh.length === 0) return kept;
  const col = kept.kind === "split" && kept.dir === "col" ? kept : { kind: "split", dir: "col", sizes: [1], items: [kept] };
  return normalize({ ...col, sizes: [...col.sizes, ...fresh.map(() => 1 / (col.items.length + fresh.length))], items: [...col.items, ...fresh] });
}

/** A column's view, mounted by `embed(id, el)` (whose way out takes `gone`): taken down as gone when
 *  its cell is no longer one of the canvas's `cells()` (deleted), as a deleted cell's frame is, so its
 *  view asks nothing of an agent that went; a hidden cell, or the view leaving col, is not gone. */
export const columnLeaf = (embed, cells) => (id, el) => {
  const off = embed(id, el);
  return () => off(!cells().has(id));
};

/** The key a canvas's column tree is kept under in the browser. */
export const columnsKey = (canvas) => `fantastic:canvas:${canvas}:stack`;

/** The tree kept in `text` (null: none or nonsense). */
export function columnsRead(text) {
  try {
    return normalize(JSON.parse(text));
  } catch {
    return null;
  }
}
