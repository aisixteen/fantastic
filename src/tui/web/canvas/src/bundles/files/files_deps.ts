import { AgentRoster } from "./agent_roster.ts";

// WHAT THE FILE TREE AND THE PREVIEWER NEED FROM THE CANVAS (handed over at
// mount by `canvas.ts`, like the canvas-list's deps), and what the cells share
// across the page: the agent index, the selection, and the "draw again" call.

export type Rec = Record<string, unknown>;

/** Something drawn that can be taken down. */
export interface Mounted {
  unmount(): void;
}

export interface FilesDeps {
  /** this canvas's host agents, the registry synced first */
  hostAgents(): Promise<Rec[]>;
  /** the same, as the page has them now (no host round trip) */
  hostRecords(): Rec[];
  /** the canvas's own `reflect` with the full tree: what a tree cell reads of ITS CANVAS (its `$parent`) */
  reflectParent(): Promise<unknown>;
  /** the cells showing agent `id` (the cell itself, or cells fronting it) */
  cellsFor(id: string): string[];
  /** whether cell `id` is hidden from its view (#133: its agent runs on) */
  isHidden(cell: string): boolean;
  moveTo(viewId: string): void;
  /** VIEW agent `id`'s cell (`focus`: ⌘-click — focus it on its view instead) */
  view(id: string, focus: boolean): void;
  /** the agent viewed now */
  viewed(): string;
  /** macOS: ⌘ is the focus modifier (Ctrl-click is the Mac's right click) */
  mac: boolean;
  /** open host agent `id` in a new cell, drawn by its own view */
  open(id: string): void;
  /** a host agent added in the background and not shown yet (NEW) */
  fresh(id: string): boolean;
  freshIds(): string[];
  /** delete host agent `id` (its own act: ✕ on a cell only hides it) */
  deleteAgent(id: string): void;
  /** agent `agentId`'s own live view, inside `el` (its renderer) */
  mountAgentView(agentId: string, el: HTMLElement, selfId: string): Promise<Mounted>;
}

/** Whether an agent's cells are ALL hidden (#133): it runs, and no cell shows it.
 *  An agent with no cell at all is not hidden — it is simply not shown. */
export function allHidden(cells: string[], isHidden: (cell: string) => boolean): boolean {
  return cells.length > 0 && cells.every(isHidden);
}

let deps: FilesDeps | null = null;

/** The canvas hands its wiring over, at mount. */
export function setFilesDeps(d: FilesDeps): void {
  deps = d;
}

export function filesDeps(who: string): FilesDeps {
  if (deps === null) throw new Error(`${who}: the canvas is not mounted`);
  return deps;
}

/** The folder ↔ id index of the previewer's lookups (empty: the files agent exposes no agent folder). */

// ─── THE CANVAS'S AGENTS ────────────────────────────────────────────────────

let roster: AgentRoster | null = null;
export const getRoster = (): AgentRoster | null => roster;

/** The page's one roster of the canvas's agents, started by whichever cell mounts first. */
export function ensureRoster(): AgentRoster {
  if (roster === null) {
    roster = new AgentRoster(() => filesDeps("roster").reflectParent(), drawAll);
    void roster.request();
  }
  return roster;
}

/** Reflect the canvas again (coalesced; a no-op before any cell is up). */
export function rosterAgain(): void {
  void roster?.request();
}

// ─── THE SELECTION BUS ──────────────────────────────────────────────────────

/** What the tree has selected: a path, or (an agent with no folder on disk) just its id. */
export interface Selection {
  path: string | null;
  agent: string | null;
}

let current: Selection | null = null;
const listeners = new Set<(s: Selection | null, from: string) => void>();

/** The tree `from` selects `s`: every following preview shows it. */
export function select(s: Selection | null, from: string): void {
  current = s;
  for (const fn of [...listeners]) fn(s, from);
}

export const selection = (): Selection | null => current;

export function onSelection(fn: (s: Selection | null, from: string) => void): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

// ─── THE FILES SHOWN (the debug page hook's `open_files`, #922) ─────────────

/** What a previewer shows: its cell, its file or folder (null: none), and whether it follows the tree's selection. */
export interface Shown {
  cell: string;
  path: string | null;
  follow: boolean;
}

const shownBy = new Map<string, () => Shown>();

/** Previewer `cell` reports what it shows through `read`; the call returned stops it. */
export function showing(cell: string, read: () => Shown): () => void {
  shownBy.set(cell, read);
  return () => {
    if (shownBy.get(cell) === read) shownBy.delete(cell);
  };
}

/** What every previewer shows now. */
export const filesShown = (): Shown[] => [...shownBy.values()].map((read) => read());

// ─── DRAWING AGAIN ──────────────────────────────────────────────────────────

const drawers = new Set<() => void>();
let lastIds = "";

export function onRender(fn: () => void): () => void {
  drawers.add(fn);
  return () => drawers.delete(fn);
}

/** The root of a record set: the first (by id) whose parent is not in it. */
export function rootOf(recs: Rec[]): string {
  const ids = new Set(recs.map((r) => String(r["id"])));
  const roots = recs.filter((r) => typeof r["parent_id"] !== "string" || !ids.has(r["parent_id"])).map((r) => String(r["id"]));
  return roots.sort()[0] ?? "";
}

/** Draw every tree and preview again from what they hold. */
export function drawAll(): void {
  for (const fn of [...drawers]) fn();
}

/** The canvas says something changed: draw every tree again (decorations only — no
 *  re-listing), and reflect the canvas again when the set of cells changed. */
export function renderFileTrees(): void {
  if (deps !== null) {
    const ids = deps.hostRecords().map((r) => String(r["id"])).sort().join("\n");
    if (ids !== lastIds) {
      lastIds = ids;
      rosterAgain();
    }
  }
  drawAll();
}
