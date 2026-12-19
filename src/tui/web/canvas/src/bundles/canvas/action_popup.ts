// THE ACTION POPUP — opened WHERE you want something (a double click on empty
// canvas, or ⌘K / Ctrl-K at the pointer), macOS-Launchpad style: a text field on
// top, and below it a GRID of icon tiles: every pick makes an agent on this
// canvas (its frame follows the canvas's `frame` event):
//
//   host     terminal · python agent · mcp connector
//   coding   the coding agents the canvas's `presets` names
//
// Typing FILTERS the tiles; a kind typed exactly offers only that kind.
// ←↑↓→ move across the grid, ⏎ goes, esc / a click away closes; a pick replaces
// the popup.

import { tint, tok } from "../skin/css.ts";

export type Pick =
  | { kind: "terminal" }
  | { kind: "mcp" }
  | { kind: "files" }
  | { kind: "bundle"; starter: string }
  | { kind: "coding"; name: string; path: string };

export interface Presets {
  /** the known coding agents found on the person's login PATH (the finder's answer) */
  coding?: Array<{ name: string; path: string }>;
  /** the coding agents' finder: the exec agent that runs [`PROGRAMS_ARGV`] */
  programs?: string;
  /** the records a pick makes, as the canvas's presets give them: `terminal` (an exec
   *  agent), `file` (a file view, its line on the project's files bridge included), `group`
   *  (a view group, made when a cell is dropped on another) */
  records?: { terminal: Record<string, unknown>; file: Record<string, unknown>; group?: Record<string, unknown> };
  /** the agent whose renderer is the left column (kernels | agents), beside the canvas */
  sidebar?: string;
}

/** THE CODING AGENTS the menu knows (owner 2026-10-08): LAUNCHERS — a tile
 *  starts the human's own installed program, interactive, in a terminal cell;
 *  nothing is automated, no login is touched. Found by name on the person's login PATH
 *  (the presets' `programs` finder, [`PROGRAMS_ARGV`]).
 *  Their glyphs are the menu's own outline icons, never a vendor's logo. */
export const CODING_AGENTS: ReadonlyArray<{ name: string; icon: Icon; section?: Section }> = [
  // fantastic itself FIRST among the coding agents (owner 2026-10-12)
  { name: "fantastic", icon: "fantastic" },
  { name: "claude", icon: "claude" },
  { name: "codex", icon: "codex" },
  { name: "aider", icon: "aider" },
  { name: "opencode", icon: "opencode" },
];

/** THE ONE LINE the coding agents' finder runs (its record's one `allowed` entry, in the
 *  blueprint): `command -v` for each through the person's own login shell, so a tool that
 *  is only on the login PATH is found. */
export const PROGRAMS_ARGV: readonly string[] = ["sh", "-c", 'exec "$SHELL" -l -c "command -v fantastic claude codex aider opencode"'];

/** The coding agents in the finder's output `lines` (the exec agent's rows, `{line}`:
 *  `command -v` prints one full path per found program), in [`CODING_AGENTS`] order; a line that is no path (an alias, a
 *  function, a shell's noise) is passed over. Pure. */
export function codingOf(lines: unknown): Array<{ name: string; path: string }> {
  const found = new Map<string, string>();
  for (const row of Array.isArray(lines) ? lines : []) {
    const l = row !== null && typeof row === "object" ? (row as Record<string, unknown>)["line"] : undefined;
    if (typeof l !== "string") continue;
    const path = l.trim();
    if (!path.startsWith("/")) continue;
    const name = path.slice(path.lastIndexOf("/") + 1);
    if (!found.has(name)) found.set(name, path);
  }
  return CODING_AGENTS.filter((a) => found.has(a.name)).map((a) => ({ name: a.name, path: found.get(a.name)! }));
}

/** `p` with the coding agents the finder found (kept from an earlier open, or just
 *  landed); `p` as it is while none came. Pure. */
export function withCoding(p: Presets | null, coding: Presets["coding"]): Presets | null {
  return coding === undefined ? p : { ...(p ?? {}), coding };
}

/** The exec leg's `allowed` entry for EXACTLY `argv` (shell-quoted, space-joined, regex-
 *  escaped) — `kern/terminal.rs` `line_record`. */
export function exactLine(argv: string[]): string {
  const quote = (a: string): string => (a !== "" && /^[\w@%+=:,./-]+$/.test(a) ? a : `'${a.replace(/'/g, `'"'"'`)}'`);
  return argv.map(quote).join(" ").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export type Section = "host" | "coding";
export type Icon = "ask" | "terminal" | "agent" | "bundle" | "chat" | "tree" | "preview" | "backgrounds" | "tips" | "claude" | "codex" | "aider" | "opencode" | "fantastic" | "mcp" | "store";

export interface Tile {
  icon: Icon;
  label: string;
  hint: string;
  pick: Pick;
  section: Section;
}

/** The parts the popup draws (`data-part`, #921; a keyed part is its name and a colon). */
export const PARTS = ["action-popup", "action-input", "tile:", "tile-label"] as const;

/** Tiles per row. */
export const COLS = 5;

const KINDS: Array<[string, Pick, Icon, Section]> = [
  ["terminal", { kind: "terminal" }, "terminal", "host"],
  // a NEW python agent: a program folder from the CLI's starter, and one
  // py_agent agent holding its record
  ["python agent", { kind: "bundle", starter: "python_agent" }, "bundle", "host"],
  // ONE remote MCP server as a host agent: its tools are its verbs
  ["mcp connector", { kind: "mcp" }, "mcp", "host"],
  // the project's files, live: a folder view agent of the project (its renderer the tree)
  ["file tree", { kind: "files" }, "tree", "host"],
];
/** The groups in DRAWN order — the flat tile order follows it (arrow keys walk it). */
const SECTIONS: Section[] = ["host", "coding"];

/** The tiles for what is typed, in order (sections in order). Pure. */
export function tiles(typed: string, presets: Presets | null): Tile[] {
  const t = typed.trim();
  const low = t.toLowerCase();
  const out: Tile[] = [];
  const exact = KINDS.find(([k]) => k.toLowerCase() === low);
  if (exact) return [{ icon: exact[2], label: exact[0], hint: "", pick: exact[1], section: exact[3] }];
  for (const [k, pick, icon, section] of KINDS) {
    if (!t || k.toLowerCase().startsWith(low)) out.push({ icon, label: k, hint: "", pick, section });
  }
  for (const c of presets?.coding ?? []) {
    if (t && !c.name.startsWith(low)) continue;
    const known = CODING_AGENTS.find((a) => a.name === c.name);
    // no path under the tile (owner 2026-10-09): the name is enough
    out.push({ icon: known?.icon ?? "terminal", label: c.name, hint: "", pick: { kind: "coding", name: c.name, path: c.path }, section: known?.section ?? "coding" });
  }
  // stable by group
  return SECTIONS.flatMap((sec) => out.filter((x) => x.section === sec));
}

/** A tile's place on the drawn grid: its visual row and column. */
export interface Cell {
  row: number;
  col: number;
}

/** ARROW-KEY MOVE BY GRID POSITION (owner 2026-10-09: ↑↓ moved by item index,
 *  and every group starts a new row, so it landed in the wrong place): ← → step
 *  through the tiles in order; ↑ ↓ go to the tile in the row above / below in
 *  the SAME column — or the nearest one when that row is shorter. `cells` are
 *  the tiles' drawn positions (the popup reads them off the DOM, so the phone's
 *  one-column list moves right too). */
export function move(sel: number, key: string, cells: readonly Cell[]): number {
  const n = cells.length;
  if (n === 0) return 0;
  if (key === "ArrowRight") return Math.min(n - 1, sel + 1);
  if (key === "ArrowLeft") return Math.max(0, sel - 1);
  if (key !== "ArrowDown" && key !== "ArrowUp") return sel;
  const cur = cells[sel]!;
  const rows = [...new Set(cells.map((c) => c.row))].sort((a, b) => a - b);
  const at = rows.indexOf(cur.row);
  const want = rows[key === "ArrowDown" ? at + 1 : at - 1];
  if (want === undefined) return sel;
  let best = sel;
  let dist = Infinity;
  cells.forEach((c, i) => {
    if (c.row !== want) return;
    const d = Math.abs(c.col - cur.col);
    if (d < dist) {
      dist = d;
      best = i;
    }
  });
  return best;
}

/** The grid positions of `n` tiles laid out section by section, `cols` per
 *  row, each section starting a new row — the desktop layout, as drawn. */
export function layout(counts: readonly number[], cols: number = COLS): Cell[] {
  const out: Cell[] = [];
  let row = 0;
  for (const n of counts) {
    for (let i = 0; i < n; i++) out.push({ row: row + Math.floor(i / cols), col: i % cols });
    if (n > 0) row += Math.ceil(n / cols);
  }
  return out;
}

// ── icons: inline SVG, 24×24, stroke = currentColor ─────────────────────────
const PATH: Record<Icon, string> = {
  ask: '<path d="M12 3l1.8 4.7L18.5 9.5l-4.7 1.8L12 16l-1.8-4.7L5.5 9.5l4.7-1.8z"/><path d="M18 15l.8 2.2L21 18l-2.2.8L18 21l-.8-2.2L15 18l2.2-.8z"/>',
  terminal: '<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M7 9l3 3-3 3M12.5 15H17"/>',
  agent: '<circle cx="12" cy="12" r="3"/><path d="M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1"/>',
  bundle: '<path d="M12 3l1.8 4.7L18.5 9.5l-4.7 1.8L12 16l-1.8-4.7L5.5 9.5l4.7-1.8z"/><rect x="15" y="15" width="6" height="6" rx="1.5"/>',
  tree: '<rect x="4" y="4" width="16" height="16" rx="2"/><path d="M9 4v16M12 9h5M12 13h5"/>',
  preview: '<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h6"/>',
  tips: '<path d="M9 18h6M10 21h4"/><path d="M12 3a6 6 0 0 0-3.6 10.8c.7.6 1.1 1.4 1.1 2.2h5c0-.8.4-1.6 1.1-2.2A6 6 0 0 0 12 3z"/>',
  store: '<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v6c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>',
  backgrounds: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M3 15l5-5 4 4 3-3 6 6"/><circle cx="16" cy="9" r="1.5"/>',
  // the coding agents: plain outline marks of the menu's own, no vendor logo
  claude: '<path d="M12 3v18M3 12h18M5.6 5.6l12.8 12.8M18.4 5.6L5.6 18.4"/>',
  codex: '<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/><path d="M9 10l-2 2 2 2M15 10l2 2-2 2"/>',
  aider: '<rect x="3" y="6" width="18" height="12" rx="2"/><path d="M8 10v4M16 10v4M11 12h2"/>',
  opencode: '<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M14 4l-4 16"/>',
  fantastic: '<path d="M12 3l2.2 5.8L20 9.5l-4.5 3.9L17 20l-5-3.2L7 20l1.5-6.6L4 9.5l5.8-.7z"/>',
  mcp: '<circle cx="6" cy="12" r="2.5"/><circle cx="18" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M8.3 11l7.4-3.8M8.3 13l7.4 3.8"/>',
  chat: '<path d="M4 5.5A2.5 2.5 0 0 1 6.5 3h11A2.5 2.5 0 0 1 20 5.5v8a2.5 2.5 0 0 1-2.5 2.5H10l-4.5 4v-4H6.5A2.5 2.5 0 0 1 4 13.5z"/>',
};
export function iconSvg(icon: Icon): string {
  return `<svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">${PATH[icon]}</svg>`;
}

const SECTION_TITLE: Record<Section, string> = { host: "host", coding: "host · coding agents" };

const CSS = `
  .action-popup { position: fixed; z-index: 1000; width: 520px; max-width: calc(100vw - 32px);
    background: ${tok("color.surface.popup")};
    border-radius: ${tok("radius.bezel")};
    box-shadow: ${tok("shadow.popup")};
    font: 13px ${tok("font.family.sans")}; color: ${tok("color.text.primary")}; overflow: hidden; }
  .action-popup input { width: 100%; box-sizing: border-box; background: transparent; border: 0; outline: none;
    color: ${tok("color.text.bright")}; font: 20px ${tok("font.family.sans")}; padding: 14px 16px 12px 46px; }
  .action-popup .title { padding: 11px 16px 0; font-size: 11px; font-weight: 600; letter-spacing: .14em; text-transform: uppercase; color: ${tint("color.text.cool", 55)};
    cursor: grab; user-select: none; }
  .action-popup.dragging .title { cursor: grabbing; }

  .action-popup .ask { position: relative; }
  .action-popup .spark { position: absolute; left: 14px; top: 13px; color: ${tok("color.accent.base")}; }
  .action-popup .grid { border-top: 1px solid ${tint("color.ink", 8)}; padding: 6px 10px 8px; max-height: 360px; overflow-y: auto; }
  .action-popup .sect { font-size: 10px; letter-spacing: .12em; text-transform: uppercase; color: ${tint("color.text.cool", 42)}; padding: 8px 6px 4px; }
  .action-popup .row { display: grid; grid-template-columns: repeat(${COLS}, 1fr); gap: 4px; }
  .action-popup .tile { display: flex; flex-direction: column; align-items: center; gap: 5px; padding: 10px 4px 8px;
    border-radius: ${tok("radius.bubble")}; cursor: pointer; color: ${tok("color.text.primary")}; min-width: 0; }
  .action-popup .tile .ic { color: ${tok("color.accent.base")}; display: flex; }
  .action-popup .tile .lb { font-size: 12px; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .action-popup .tile .ht { font-size: 10px; color: ${tint("color.text.cool", 42)}; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .action-popup .tile.sel { background: ${tint("color.accent.base", 22)}; box-shadow: inset 0 0 0 1px ${tint("color.accent.base", 45)}; }
  .action-popup .foot { padding: 6px 16px 9px; color: ${tint("color.text.cool", 40)}; font-size: 11px; border-top: 1px solid ${tint("color.ink", 6)}; }
  /* NARROW SCREENS (a phone): one vertical list, full width, centred — each tile
     a row (icon · label · hint) */
  @media (max-width: 640px) {
    .action-popup { left: 8px !important; right: 8px !important; width: auto; top: 12vh !important; max-height: 76vh; display: flex; flex-direction: column; }
    .action-popup .grid { max-height: none; flex: 1; min-height: 0; }
    .action-popup .row { grid-template-columns: 1fr; gap: 2px; }
    .action-popup .tile { flex-direction: row; justify-content: flex-start; gap: 12px; padding: 10px 10px; }
    .action-popup .tile .lb { font-size: 15px; }
    .action-popup .tile .ht { margin-left: auto; font-size: 11px; }
    .action-popup input { font-size: 18px; }
    .action-popup .foot { display: none; }
  }
`;

function ensureStyle(): void {
  if (document.getElementById("fantastic-action-popup-style")) return;
  const s = document.createElement("style");
  s.id = "fantastic-action-popup-style";
  s.textContent = CSS;
  document.head.appendChild(s);
}

/** Open the popup at a screen point. `onPick` gets the choice; the popup is
 *  gone by then. Returns a closer. */
export function openActionPopup(opts: {
  screenX: number;
  screenY: number;
  presets: Presets | null;
  /** the coding agents, when the finder answers after the popup opened: the tiles fill in */
  programs?: Promise<Presets["coding"]>;
  /** the popup's title (the selector agent's record) */
  title: string;
  onPick: (p: Pick) => void;
  /** it is gone — picked, escaped or clicked away */
  onClose?: () => void;
  /** the popup was dragged: the INSERT POINT moved with it, to this screen point */
  onMove?: (screenX: number, screenY: number) => void;
}): () => void {
  ensureStyle();
  document.querySelector(".action-popup")?.remove();
  const box = document.createElement("div");
  box.className = "action-popup";
  box.dataset["part"] = "action-popup";
  box.style.left = `${Math.max(16, Math.min(opts.screenX - 40, window.innerWidth - 536))}px`;
  box.style.top = `${Math.max(16, Math.min(opts.screenY - 24, window.innerHeight - 480))}px`;
  const spark = document.createElement("span");
  spark.className = "spark";
  spark.innerHTML = iconSvg("ask");
  const input = document.createElement("input");
  input.placeholder = "ask, or search…";
  input.dataset["part"] = "action-input";
  const grid = document.createElement("div");
  grid.className = "grid";
  const foot = document.createElement("div");
  foot.className = "foot";
  foot.textContent = "←↑↓→ pick · ⏎ go · esc close · drag the title to move the spot";
  const title = document.createElement("div");
  title.className = "title";
  title.textContent = opts.title;
  const ask = document.createElement("div");
  ask.className = "ask";
  ask.append(spark, input);
  box.append(title, ask, grid, foot);
  document.body.appendChild(box);
  // the insert point: the header drags the popup AND it (same offset)
  const ins = { x: opts.screenX, y: opts.screenY };
  title.addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const sx = e.clientX, sy = e.clientY;
    const bx = box.offsetLeft, by = box.offsetTop, ix = ins.x, iy = ins.y;
    box.classList.add("dragging");
    const mv = (ev: MouseEvent): void => {
      const dx = ev.clientX - sx, dy = ev.clientY - sy;
      box.style.left = `${bx + dx}px`;
      box.style.top = `${by + dy}px`;
      ins.x = ix + dx;
      ins.y = iy + dy;
    };
    const up = (): void => {
      box.classList.remove("dragging");
      window.removeEventListener("mousemove", mv);
      window.removeEventListener("mouseup", up);
      opts.onMove?.(ins.x, ins.y);
      input.focus();
    };
    window.addEventListener("mousemove", mv);
    window.addEventListener("mouseup", up);
  });

  let sel = 0;
  let current: Tile[] = [];
  let done = false;
  const close = (): void => {
    if (done) return;
    done = true;
    box.remove();
    document.removeEventListener("mousedown", away, true);
    opts.onClose?.();
  };
  const go = (t: Tile | undefined): void => {
    if (!t) return;
    close();
    opts.onPick(t.pick);
  };
  let presets = opts.presets;
  void opts.programs?.then((coding) => {
    if (done) return;
    presets = withCoding(presets, coding);
    render();
  });
  const render = (): void => {
    current = tiles(input.value, presets);
    sel = Math.min(sel, Math.max(0, current.length - 1));
    const parts: HTMLElement[] = [];
    let i = 0;
    for (const section of SECTIONS) {
      const these = current.filter((t) => t.section === section);
      if (these.length === 0) continue;
      const h = document.createElement("div");
      h.className = "sect";
      h.textContent = SECTION_TITLE[section];
      const row = document.createElement("div");
      row.className = "row";
      for (const t of these) {
        const idx = i++;
        const el = document.createElement("div");
        el.className = "tile" + (idx === sel ? " sel" : "");
        el.dataset["section"] = section;
        el.dataset["kind"] = t.pick.kind;
        el.dataset["part"] = `tile:${t.pick.kind}`;
        el.innerHTML = `<span class="ic">${iconSvg(t.icon)}</span><span class="lb"></span><span class="ht"></span>`;
        (el.children[1] as HTMLElement).textContent = t.label;
        (el.children[1] as HTMLElement).dataset["part"] = "tile-label";
        (el.children[2] as HTMLElement).textContent = t.hint;
        el.title = t.hint ? `${t.label} — ${t.hint}` : t.label;
        el.addEventListener("mousedown", (e) => {
          e.preventDefault();
          go(t);
        });
        row.appendChild(el);
      }
      parts.push(h, row);
    }
    grid.replaceChildren(...parts);
    grid.querySelector(".tile.sel")?.scrollIntoView({ block: "nearest" });
  };
  input.addEventListener("input", () => {
    sel = 0;
    render();
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp" || ((e.key === "ArrowLeft" || e.key === "ArrowRight") && input.value === "")) {
      // ← → move tiles only while the field is empty (else they edit the text)
      e.preventDefault();
      sel = move(sel, e.key, drawnCells());
      render();
    } else if (e.key === "Enter") {
      e.preventDefault();
      go(current[sel]);
    }
  });
  // the tiles' drawn grid positions (rows by their top, columns by their left)
  const drawnCells = (): Cell[] => {
    const els = [...grid.querySelectorAll<HTMLElement>(".tile")];
    const tops = [...new Set(els.map((x) => x.offsetTop))].sort((a, b) => a - b);
    return els.map((x) => {
      const row = tops.indexOf(x.offsetTop);
      const col = els.filter((y) => y.offsetTop === x.offsetTop && y.offsetLeft < x.offsetLeft).length;
      return { row, col };
    });
  };
  const away = (e: MouseEvent): void => {
    if (!box.contains(e.target as Node)) close();
  };
  document.addEventListener("mousedown", away, true);
  render();
  input.focus();
  return close;
}
