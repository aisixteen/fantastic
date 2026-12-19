import { AgentRoster } from "./agent_roster.js";

// WHAT THE FILE TREE AND THE PREVIEWER NEED FROM THE CANVAS (handed over at
// mount by `canvas.js`, like the canvas-list's deps), and what the cells share
// across the page: the agent index, the selection, and the "draw again" call.

/** Whether an agent's cells are ALL hidden (#133): it runs, and no cell shows it.
 *  An agent with no cell at all is not hidden — it is simply not shown. */
export function allHidden(cells, isHidden) {
  return cells.length > 0 && cells.every(isHidden);
}

let deps = null;

/** The canvas hands its wiring over, at mount. */
export function setFilesDeps(d) {
  deps = d;
}

export function filesDeps(who) {
  if (deps === null) throw new Error(`${who}: the canvas is not mounted`);
  return deps;
}

/** The folder ↔ id index of the previewer's lookups (empty: the files agent exposes no agent folder). */

// ─── THE CANVAS'S AGENTS ────────────────────────────────────────────────────

let roster = null;
export const getRoster = () => roster;

/** The page's one roster of the canvas's agents, started by whichever cell mounts first. */
export function ensureRoster() {
  if (roster === null) {
    roster = new AgentRoster(() => filesDeps("roster").reflectParent(), drawAll);
    void roster.request();
  }
  return roster;
}

/** Reflect the canvas again (coalesced; a no-op before any cell is up). */
export function rosterAgain() {
  void roster?.request();
}

// ─── THE SELECTION BUS ──────────────────────────────────────────────────────

let current = null;
const listeners = new Set();

/** The tree `from` selects `s`: every following preview shows it. */
export function select(s, from) {
  current = s;
  for (const fn of [...listeners]) fn(s, from);
}

export const selection = () => current;

export function onSelection(fn) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

// ─── THE FILES SHOWN (the debug page hook's `open_files`, #922) ─────────────

const shownBy = new Map();

/** Previewer `cell` reports what it shows through `read`; the call returned stops it. */
export function showing(cell, read) {
  shownBy.set(cell, read);
  return () => {
    if (shownBy.get(cell) === read) shownBy.delete(cell);
  };
}

/** What every previewer shows now. */
export const filesShown = () => [...shownBy.values()].map((read) => read());

// ─── DRAWING AGAIN ──────────────────────────────────────────────────────────

const drawers = new Set();
let lastIds = "";

export function onRender(fn) {
  drawers.add(fn);
  return () => drawers.delete(fn);
}

/** The root of a record set: the first (by id) whose parent is not in it. */
export function rootOf(recs) {
  const ids = new Set(recs.map((r) => String(r["id"])));
  const roots = recs.filter((r) => typeof r["parent_id"] !== "string" || !ids.has(r["parent_id"])).map((r) => String(r["id"]));
  return roots.sort()[0] ?? "";
}

/** Draw every tree and preview again from what they hold. */
export function drawAll() {
  for (const fn of [...drawers]) fn();
}

/** The canvas says something changed: draw every tree again (decorations only — no
 *  re-listing), and reflect the canvas again when the set of cells changed. */
export function renderFileTrees() {
  if (deps !== null) {
    const ids = deps.hostRecords().map((r) => String(r["id"])).sort().join("\n");
    if (ids !== lastIds) {
      lastIds = ids;
      rosterAgain();
    }
  }
  drawAll();
}
