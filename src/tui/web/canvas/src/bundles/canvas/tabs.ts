// THE TAB MODEL (#149): which agents share one frame, as pure functions. A frame is a HOST cell
// with a tab strip; each tab is one agent of the canvas (agents only, maintainer 2026-10-20); the
// host's own agent is its first tab. No DOM, no socket, nothing persisted here. There are no
// `tab`/`untab`/`select_tab` verbs (owner, 2026-12-13): the tab set is to be saved in the canvas
// record's config and changed with the existing `update_agent`; these functions compute the next
// set and `canvas.ts` binds none of them yet (see #149 for what is open).

/** One frame's tabs: the agents it shows, in strip order, and the one shown. */
export interface TabSet {
  tabs: string[];
  active: string;
}

/** Every tabbed frame of a canvas, by its host cell. A frame with one agent has no entry. */
export type TabSets = Readonly<Record<string, TabSet>>;

/** The tab sets off the wire, every malformed entry dropped (an id twice keeps its first). */
export function tabSetsOf(raw: unknown): Record<string, TabSet> {
  const out: Record<string, TabSet> = {};
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return out;
  const seen = new Set<string>();
  for (const [host, v] of Object.entries(raw as Record<string, unknown>)) {
    const r = v as Record<string, unknown> | null;
    if (r === null || typeof r !== "object" || !Array.isArray(r["tabs"])) continue;
    const tabs = (r["tabs"] as unknown[]).filter((t): t is string => typeof t === "string" && t !== "" && !seen.has(t));
    if (tabs[0] !== host || tabs.length < 2) continue;
    tabs.forEach((t) => seen.add(t));
    const active = typeof r["active"] === "string" && tabs.includes(r["active"]) ? r["active"] : host;
    out[host] = { tabs, active };
  }
  return out;
}

/** The frame that shows `id`: its host, or `id` itself when it is in no frame's strip. */
export function shownIn(sets: TabSets, id: string): string {
  for (const [host, s] of Object.entries(sets)) if (s.tabs.includes(id)) return host;
  return id;
}

/** `sets` with `id` out of every strip: a frame left with one agent is no frame; the active tab, if
 *  it went, passes to its neighbour; a host that leaves hands its frame to the next tab. */
function without(sets: TabSets, id: string): Record<string, TabSet> {
  const out: Record<string, TabSet> = {};
  for (const [host, s] of Object.entries(sets)) {
    const i = s.tabs.indexOf(id);
    if (i < 0) {
      out[host] = s;
      continue;
    }
    const tabs = s.tabs.filter((t) => t !== id);
    if (tabs.length < 2) continue;
    const active = s.active === id ? tabs[Math.min(i, tabs.length - 1)]! : s.active;
    out[tabs[0]!] = { tabs, active };
  }
  return out;
}

/** A drop of `id` (a tree row or a cell dragged by its head) onto the frame showing `into`: `id`
 *  joins its strip and is shown. A cell with tabs brings all of them, in order. An agent already
 *  in that strip is only selected (never a second tab); one in another strip moves. */
export function tabInto(sets: TabSets, into: string, id: string): Record<string, TabSet> {
  const host = shownIn(sets, into);
  const from = shownIn(sets, id);
  if (from === host) return selectTab(sets, host, id);
  const moving = from === id && sets[id] !== undefined ? sets[id].tabs : [id];
  let rest: Record<string, TabSet> = { ...sets };
  for (const t of moving) rest = without(rest, t);
  const now = shownIn(rest, host) === host ? rest[host] : undefined;
  const tabs = [...(now?.tabs ?? [host]), ...moving.filter((t) => t !== host)];
  rest[host] = { tabs, active: id };
  return rest;
}

/** Tab `tab` of the frame showing `cell` dragged out (or closed): it is its own cell again. */
export function untab(sets: TabSets, cell: string, tab: string): Record<string, TabSet> {
  const host = shownIn(sets, cell);
  if (sets[host] === undefined || !sets[host].tabs.includes(tab)) return { ...sets };
  return without(sets, tab);
}

/** Tab `tab` shown in the frame showing `cell` (unchanged when it is not one of its tabs). */
export function selectTab(sets: TabSets, cell: string, tab: string): Record<string, TabSet> {
  const host = shownIn(sets, cell);
  const s = sets[host];
  if (s === undefined || !s.tabs.includes(tab)) return { ...sets };
  return { ...sets, [host]: { ...s, active: tab } };
}

/** Tab `tab` moved to place `at` along its strip; the host stays first, so a tab goes no further
 *  left than second and the host does not move. */
export function reorderTab(sets: TabSets, cell: string, tab: string, at: number): Record<string, TabSet> {
  const host = shownIn(sets, cell);
  const s = sets[host];
  if (s === undefined || tab === host || !s.tabs.includes(tab)) return { ...sets };
  const tabs = s.tabs.filter((t) => t !== tab);
  tabs.splice(Math.max(1, Math.min(at, tabs.length)), 0, tab);
  return { ...sets, [host]: { ...s, tabs } };
}
