// THE DOCK'S PAGE STATE (#1099): what the canvas decides about view groups, as pure functions.
// Inputs (the groups' layouts, the cells, a drag's point and the targets under it) go in; display
// state and the steps to send come out. No DOM, no socket: `dock_page.js` reads the page, calls
// these and binds what they return.

import { dropZone, insert, leaf, members, normalize } from "./dock.js";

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
 *  `{kind: "create", payload, layout}` (a new group at the target's place). */
export function dropSteps(docked, cells, id, target, zone) {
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
  return [...out, { kind: "create", payload: { type: "create", record: { handler_module: GROUP, display_name: "group", layout }, meta }, layout }];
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
