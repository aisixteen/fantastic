import { badge } from "./agent_roster.ts";
import type { AgentInfo } from "./agent_roster.ts";
import type { DragItem } from "./drag.ts";
import { FANTASTIC } from "./paths.ts";
import type { Row, TreeNode } from "./tree_model.ts";

// THE FILE TREE'S DISPLAY STATE (#923), pure: what each row of the panel shows (its marks, its
// glyphs, its text, its title, its buttons), the agents' group, the head's labels, what a row
// drags and what activating an agent does. Inputs in (the tree model's rows, the canvas's
// agents, the marks), display state out; `tree_panel.ts` only binds the DOM to it.

/** A record of the host, by key (`files_deps.ts` `Rec`). */
type Rec = Record<string, unknown>;

/** What the page knows of an agent, for its row. */
export interface Deco {
  id: string;
  glyph: string;
  handler: string;
  /** the canvas reflected it, or this page holds its cell: it is live here */
  loaded: boolean;
  cells: string[];
  /** every cell of it is off its view (#133) */
  hidden: boolean;
  viewed: boolean;
  fresh: boolean;
  name: string;
  /** its display name when it differs from its id ("" otherwise) */
  dn: string;
}

/** What `decoOf` reads of the page about one agent. */
export interface DecoInput {
  id: string;
  /** its host record, when the host lists it */
  rec: Rec | undefined;
  /** what the canvas's reflect says of it */
  info: AgentInfo | undefined;
  /** its cells on this page */
  cells: string[];
  /** every cell of it is off its view */
  hidden: boolean;
  viewed: boolean;
  fresh: boolean;
}

/** A record's non-empty string at `k`. */
export const str = (r: Rec | undefined, k: string): string | undefined => (typeof r?.[k] === "string" && r[k] !== "" ? (r[k] as string) : undefined);

export function decoOf(i: DecoInput): Deco {
  const handler = str(i.rec, "handler_module") ?? i.info?.handler ?? "";
  const dn = str(i.rec, "display_name") ?? i.info?.displayName ?? "";
  return {
    id: i.id,
    glyph: badge(handler),
    handler,
    loaded: i.rec !== undefined || i.info !== undefined,
    cells: i.cells,
    hidden: i.hidden,
    viewed: i.viewed,
    fresh: i.fresh,
    name: i.id,
    dn: dn !== i.id ? dn : "",
  };
}

/** What a plain activation of an agent's row does: view its first cell, open it in one, or nothing (not loaded here). */
export function activationOf(a: Deco, cellsNow: readonly string[]): { view: string } | { open: string } | null {
  if (!a.loaded) return null;
  if (cellsNow.length > 0) return { view: cellsNow[0]! };
  if (a.handler !== "") return { open: a.id };
  return null;
}

/** A row's key: its path, or `agent:<id>` for an agent with no folder on disk. */
export const rowKey = (path: string | null, agent: string | undefined): string => path ?? `agent:${agent ?? ""}`;

/** What a row is drawn from: a tree row (`path`) or an agent's row (`agent`). */
export interface RowInput {
  path: string | null;
  depth: number;
  agent: Deco | null;
  type: "dir" | "file";
  open: boolean;
  name: string;
  count: string;
  status: string;
  err?: string;
}

/** What the panel's tree state adds to a row. */
export interface RowMarks {
  selected: string | null;
  cursor: string | null;
  marks: readonly string[];
  /** the page runs on a Mac (⌘ for the focus click) */
  mac: boolean;
}

/** ONE ROW AS THE PANEL DRAWS IT. */
export interface RowView {
  key: string;
  path: string | null;
  agent: string | null;
  /** what it drags (`agent`, `file`, `dir`), when it is a drag source */
  kind: "agent" | "file" | "dir" | null;
  draggable: boolean;
  /** `aria-expanded`, on a folder row */
  expanded: boolean | null;
  /** its classes beside `ft-row` */
  classes: string[];
  /** its semantic part (`tree-row:<path>`; `tree-row:<key>` for an agent with no folder) and its flags, as the driver reads them (#921) */
  part: string;
  flags: string;
  paddingLeft: number;
  twisty: string;
  glyph: string;
  name: string;
  /** ` · <id>` after the name, when the agent has a display name of its own */
  idSuffix: string | null;
  count: string;
  status: string;
  title: string;
  /** the ↗ button's title, when the row has one */
  go: string | null;
  /** the ⌫ button's title, when the row has one */
  del: string | null;
}

export function rowView(r: RowInput, m: RowMarks): RowView {
  const a = r.agent;
  const key = rowKey(r.path, a?.id);
  const classes: string[] = [];
  let expanded: boolean | null = null;
  if (r.path !== null) {
    if (r.path === FANTASTIC) classes.push("fantastic");
    if (r.path === m.selected) classes.push("sel");
    if (r.path === m.cursor) classes.push("cur");
    if (r.type === "dir") expanded = r.open;
  }
  if (m.marks.includes(key)) classes.push("marked");
  // a drag source (#134, #135): an agent loaded here, a file, a folder. An agent not loaded
  // here (or one on another canvas) is not dragged: the canvas cannot show it.
  let kind: RowView["kind"] = null;
  if (a !== null) {
    if (a.loaded) kind = "agent";
  } else if (r.path !== null) kind = r.type;
  const draggable = kind !== null;
  let title = r.path === null ? r.name : r.path === "" ? "the project folder" : r.path;
  if (r.err !== undefined) {
    classes.push("err");
    title += ` — ${r.err}`;
  }
  let name = r.name;
  let idSuffix: string | null = null;
  let go: string | null = null;
  let del: string | null = null;
  if (a !== null) {
    classes.push("agent", "host");
    // hidden (#133): every cell of it is off its view — shown, it is not "has-cell"
    if (a.hidden) classes.push("hidden");
    else if (a.cells.length > 0) classes.push("has-cell");
    if (a.viewed) classes.push("viewed");
    if (a.fresh) classes.push("fresh");
    if (!a.loaded) classes.push("unloaded");
    if (a.dn !== "") {
      name = a.dn;
      idSuffix = ` · ${a.id}`;
    }
    const fkey = m.mac ? "⌘" : "Ctrl";
    title =
      `${a.id} · ${a.handler || "?"}` +
      (!a.loaded
        ? " · not loaded"
        : a.hidden
          ? " · hidden: double-click shows its cell and views it"
          : a.cells.length > 0
            ? " · double-click: view its cell"
            : " · double-click: open it in a cell") +
      (draggable ? ` · drag onto the canvas · ${fkey}-click: select more` : "") +
      (r.path !== null ? ` · ${r.path}` : "") +
      (r.err !== undefined ? ` — ${r.err}` : "");
    if (a.loaded) go = a.cells.length > 0 ? `view the cell of ${a.id}` : `open ${a.id} in a cell`;
    if (a.handler !== "" && a.loaded) del = `delete ${a.id} (the agent, not just its view)`;
  }
  return {
    key,
    path: r.path,
    agent: a?.id ?? null,
    kind,
    draggable,
    expanded,
    classes,
    part: `tree-row:${r.path ?? key}`,
    flags: classes.join(" "),
    paddingLeft: 10 + r.depth * 12,
    twisty: r.type === "dir" && r.path !== null ? (r.open ? "▾" : "▸") : "",
    glyph: a !== null ? a.glyph : r.type === "dir" ? "📁" : "⋯",
    name,
    idSuffix,
    count: r.count,
    status: r.status,
    title,
    go,
    del,
  };
}

/** A tree row (of the model) as a row input. */
export function treeRowInput(r: Row, node: TreeNode): RowInput {
  return {
    path: r.path,
    depth: r.depth,
    agent: null,
    type: r.type,
    open: r.open,
    name: r.path === "" ? "project" : r.name,
    count: "",
    status: node.status === "error" ? "✕" : node.status === "loading" && r.type === "dir" ? "…" : "",
    ...(node.error !== undefined ? { err: node.error } : {}),
  };
}

/** An agent as its row input. */
export function agentRowInput(a: Deco): RowInput {
  const n = a.cells.length;
  return {
    path: null,
    depth: 1,
    agent: a,
    type: "file",
    open: false,
    name: a.id,
    count: a.fresh ? "new" : n > 1 ? String(n) : "",
    status: a.viewed ? "viewed" : n > 0 ? `${n} cell${n > 1 ? "s" : ""}` : "loaded",
  };
}

/** The agents' group under the tree: shown at the project root, once the roster is in, with no filter, when it has agents or an error. */
export function agentsGroupOf(
  root: string,
  roster: { done: boolean; error: string | null; ids: readonly string[] } | null,
  hostIds: readonly string[],
  filter: string,
): { title: string | null; ids: string[] } | null {
  if (root !== "" || roster?.done !== true || filter.trim() !== "") return null;
  const ids = [...new Set([...roster.ids, ...hostIds])].sort();
  if (ids.length === 0 && roster.error === null) return null;
  return { title: roster.error, ids };
}

/** The head's host label. */
export const hostLabelOf = (hostRoot: string | null): string => `◆ host${hostRoot !== null ? ` · ${hostRoot}` : ""}`;

/** The head's "new" badge: hidden with none. */
export const newBadgeOf = (fresh: readonly string[]): { hidden: boolean; text: string } => ({ hidden: fresh.length === 0, text: `${fresh.length} new` });

/** A drag source row as the item it drags. */
export function dragItemOf(kind: string | undefined, path: string | undefined, agent: string | undefined): DragItem | null {
  if (kind === "agent" && agent !== undefined) return { kind: "agent", id: agent };
  if ((kind === "file" || kind === "dir") && path !== undefined) return { kind, path };
  return null;
}

/** A row's `data-flags` with `marked` set or cleared, the others kept. */
export function flagsMarked(flags: string | undefined, on: boolean): string {
  const rest = (flags ?? "").split(" ").filter((f) => f !== "" && f !== "marked");
  return (on ? [...rest, "marked"] : rest).join(" ");
}
