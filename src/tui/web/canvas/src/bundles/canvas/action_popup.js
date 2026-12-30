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
//
// A VIEW-MODEL (#1100) and its view:
//   inputs     query (what is typed), presets (the canvas's, then with the coding agents the
//              finder found), sel (the tile the arrows chose), done
//   outputs    tiles, selected (`sel` held to the tiles shown)
//   commands   type(text), arrow(key, cells), pick(tile), go(), close()
//   services   onPick(pick), onClose(), programs (a promise of the coding agents found)

import { ViewModel, batch, computed, signal, view } from "../../client/vm.js";
import { tint, tok } from "../skin/css.js";
import { OVER_IN } from "./styles.js";

/** THE CODING AGENTS the menu knows (owner 2026-10-08): LAUNCHERS — a tile
 *  starts the human's own installed program, interactive, in a terminal cell;
 *  nothing is automated, no login is touched. Found by name on the person's login PATH
 *  (the presets' `programs` finder, [`PROGRAMS_ARGV`]).
 *  Their glyphs are the menu's own outline icons, never a vendor's logo. */
export const CODING_AGENTS = [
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
export const PROGRAMS_ARGV = ["sh", "-c", 'exec "$SHELL" -l -c "command -v fantastic claude codex aider opencode"'];

/** The coding agents in the finder's output `lines` (the exec agent's rows, `{line}`:
 *  `command -v` prints one full path per found program), in [`CODING_AGENTS`] order; a line that is no path (an alias, a
 *  function, a shell's noise) is passed over. Pure. */
export function codingOf(lines) {
  const found = new Map();
  for (const row of Array.isArray(lines) ? lines : []) {
    const l = row !== null && typeof row === "object" ? row["line"] : undefined;
    if (typeof l !== "string") continue;
    const path = l.trim();
    if (!path.startsWith("/")) continue;
    const name = path.slice(path.lastIndexOf("/") + 1);
    if (!found.has(name)) found.set(name, path);
  }
  return CODING_AGENTS.filter((a) => found.has(a.name)).map((a) => ({ name: a.name, path: found.get(a.name) }));
}

/** `p` with the coding agents the finder found (kept from an earlier open, or just
 *  landed); `p` as it is while none came. Pure. */
export function withCoding(p, coding) {
  return coding === undefined ? p : { ...(p ?? {}), coding };
}

/** The exec leg's `allowed` entry for EXACTLY `argv` (shell-quoted, space-joined, regex-
 *  escaped) — `kern/terminal.rs` `line_record`. */
export function exactLine(argv) {
  const quote = (a) => (a !== "" && /^[\w@%+=:,./-]+$/.test(a) ? a : `'${a.replace(/'/g, `'"'"'`)}'`);
  return argv.map(quote).join(" ").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** The parts the popup draws (`data-part`, #921; a keyed part is its name and a colon). */
export const PARTS = ["action-popup", "action-input", "tile:", "tile-label", "action-spot"];

/** Tiles per row. */
export const COLS = 5;

const KINDS = [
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
const SECTIONS = ["host", "coding"];

/** The tiles for what is typed, in order (sections in order). Pure. */
export function tiles(typed, presets) {
  const t = typed.trim();
  const low = t.toLowerCase();
  const out = [];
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

/** ARROW-KEY MOVE BY GRID POSITION (owner 2026-10-09: ↑↓ moved by item index,
 *  and every group starts a new row, so it landed in the wrong place): ← → step
 *  through the tiles in order; ↑ ↓ go to the tile in the row above / below in
 *  the SAME column — or the nearest one when that row is shorter. `cells` are
 *  the tiles' drawn positions (the popup reads them off the DOM, so the phone's
 *  one-column list moves right too). */
export function move(sel, key, cells) {
  const n = cells.length;
  if (n === 0) return 0;
  if (key === "ArrowRight") return Math.min(n - 1, sel + 1);
  if (key === "ArrowLeft") return Math.max(0, sel - 1);
  if (key !== "ArrowDown" && key !== "ArrowUp") return sel;
  const cur = cells[sel];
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
export function layout(counts, cols = COLS) {
  const out = [];
  let row = 0;
  for (const n of counts) {
    for (let i = 0; i < n; i++) out.push({ row: row + Math.floor(i / cols), col: i % cols });
    if (n > 0) row += Math.ceil(n / cols);
  }
  return out;
}

// ── icons: inline SVG, 24×24, stroke = currentColor ─────────────────────────
const PATH = {
  search: '<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>',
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
export function iconSvg(icon) {
  return `<svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">${PATH[icon]}</svg>`;
}

const SECTION_TITLE = { host: "On this computer", coding: "Coding agents" };

const CSS = `
  .action-popup { position: fixed; z-index: 1000; box-sizing: border-box; width: 520px; max-width: calc(100vw - 24px); padding: 14px;
    background: linear-gradient(158deg, ${tok("color.surface.cell-lit")} 0, ${tok("color.surface.cell")} 100%), ${tok("color.surface.raised")};
    border-radius: ${tok("radius.bezel")};
    box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}, ${tok("shadow.popup")};
    font: 14px/1.4 ${tok("font.family.sans")}; color: ${tok("color.text.primary")};
    animation: popup-in ${OVER_IN} ${tok("easing.standard")}; }
  @keyframes popup-in { from { opacity: 0; transform: scale(0.94); } }
  .action-popup .title { display: flex; justify-content: space-between; gap: 12px; padding: 0 4px 9px; font-size: 13px; color: ${tok("color.text.muted")};
    cursor: grab; user-select: none; -webkit-user-select: none; touch-action: none; }
  .action-popup .title b { font-size: 14px; font-weight: 650; color: ${tok("color.text.bright")}; }
  .action-popup.dragging .title { cursor: grabbing; }
  .action-popup .find { display: flex; align-items: center; gap: 9px; height: 44px; padding: 0 12px; border-radius: ${tok("radius.panel")};
    background: ${tint("color.ink", 8)}; color: ${tok("color.text.muted")}; }
  .action-popup .find:focus-within { box-shadow: 0 0 0 2px ${tok("color.accent.base")}; }
  .action-popup .find svg { flex: none; width: 18px; height: 18px; }
  .action-popup input { flex: 1; min-width: 0; height: 100%; padding: 0; background: transparent; border: 0; outline: none;
    color: ${tok("color.text.bright")}; font: 16px ${tok("font.family.sans")}; }
  .action-popup input::placeholder { color: ${tok("color.text.muted")}; opacity: 1; }
  .action-popup .grid { max-height: min(360px, calc(100vh - 200px)); overflow-y: auto; }
  .action-popup .sect { margin: 14px 6px 6px; font-size: 12.5px; color: ${tok("color.text.muted")}; }
  .action-popup .row { display: grid; grid-template-columns: repeat(${COLS}, 1fr); gap: 6px; padding: 2px; }
  .action-popup .tile { display: grid; justify-items: center; gap: 7px; padding: 13px 4px 10px; border-radius: ${tok("radius.panel")};
    cursor: pointer; text-align: center; min-width: 0; }
  .action-popup .tile .pic { display: flex; color: ${tok("color.accent.text")}; }
  .action-popup .tile .lb { font-size: 13px; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .action-popup .tile .ht { font-size: 11px; color: ${tok("color.text.muted")}; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .action-popup .tile .ht:empty { display: none; }
  .action-popup .tile:hover { background: ${tint("color.ink", 7)}; }
  .action-popup .tile.sel { background: ${tint("color.accent.base", 22)}; box-shadow: inset 0 0 0 1.5px ${tok("color.accent.base")}; }
  .action-popup .none { margin: 0; padding: 18px 6px 8px; color: ${tok("color.text.muted")}; }
  .action-popup .foot { padding: 12px 6px 0; color: ${tok("color.text.muted")}; font-size: 12.5px; }
  /* THE SPOT what is picked goes to */
  .action-spot { position: fixed; z-index: 999; width: 22px; height: 22px; margin: -11px 0 0 -11px; pointer-events: none;
    background: linear-gradient(${tok("color.accent.base")} 0 0) center / 2px 100% no-repeat, linear-gradient(${tok("color.accent.base")} 0 0) center / 100% 2px no-repeat; }
  /* NARROW SCREENS (a phone): full width, two tiles a row, each its icon beside its name */
  @media (max-width: 640px) {
    .action-popup { left: 12px !important; right: 12px !important; width: auto; top: 10vh !important; max-height: 80vh; display: flex; flex-direction: column; }
    .action-popup .grid { max-height: none; flex: 1; min-height: 0; }
    .action-popup .row { grid-template-columns: 1fr 1fr; }
    .action-popup .tile { display: flex; align-items: center; gap: 10px; padding: 11px 10px; text-align: left; }
    .action-popup .tile .lb { font-size: 15px; }
    .action-popup .foot, .action-popup .title span, .action-spot { display: none; }
  }
`;

function ensureStyle() {
  if (document.getElementById("fantastic-action-popup-style")) return;
  const s = document.createElement("style");
  s.id = "fantastic-action-popup-style";
  s.textContent = CSS;
  document.head.appendChild(s);
}

/** The popup's view-model: what is typed, the tiles it filters, the one chosen. */
export class PopupVM extends ViewModel {
  query = signal("");
  presets;
  sel = signal(0);
  done = signal(false);

  tiles = computed(() => tiles(this.query.value, this.presets.value));
  selected = computed(() => Math.min(this.sel.value, Math.max(0, this.tiles.value.length - 1)));

  constructor({ presets, programs = null, onPick, onClose = null }) {
    super();
    this.presets = signal(presets);
    this.onPick = onPick;
    this.onClose = onClose;
    // the first open: the coding tiles fill in when the finder answers
    void programs?.then((coding) => {
      if (this.done.value || this.disposed) return;
      batch(() => {
        this.presets.value = withCoding(this.presets.value, coding);
        this.sel.value = this.selected.value;
      });
    });
  }

  /** The field's text changed: the tiles filter, the first one is chosen. */
  type(text) {
    batch(() => {
      this.query.value = text;
      this.sel.value = 0;
    });
  }

  /** An arrow key: true when it moved (← → move only while the field is empty, else they edit the text). `cells` are the tiles' drawn positions. */
  arrow(key, cells) {
    const sideways = key === "ArrowLeft" || key === "ArrowRight";
    if (!sideways && key !== "ArrowDown" && key !== "ArrowUp") return false;
    if (sideways && this.query.value !== "") return false;
    this.sel.value = move(this.selected.value, key, cells);
    return true;
  }

  /** The tile is picked: the popup is gone by then. */
  pick(tile) {
    if (!tile) return;
    this.close();
    this.onPick(tile.pick);
  }

  /** The chosen tile is picked. */
  go() {
    this.pick(this.tiles.value[this.selected.value]);
  }

  close() {
    if (this.done.value) return;
    this.done.value = true;
    this.onClose?.();
    this.dispose();
  }
}

/** Open the popup at a screen point. `onPick` gets the choice; the popup is
 *  gone by then. Returns a closer. */
export function openActionPopup(opts) {
  ensureStyle();
  for (const el of document.querySelectorAll(".action-popup, .action-spot")) el.remove();
  const vm = new PopupVM(opts);
  const box = document.createElement("div");
  box.className = "action-popup";
  box.dataset["part"] = "action-popup";
  const left = Math.max(12, Math.min(opts.screenX + 16, window.innerWidth - 532));
  const top = Math.max(12, Math.min(opts.screenY - 24, window.innerHeight - 440));
  box.style.left = `${left}px`;
  box.style.top = `${top}px`;
  // it grows from its spot
  box.style.transformOrigin = `${opts.screenX - left}px ${opts.screenY - top}px`;
  const spot = document.createElement("div");
  spot.className = "action-spot";
  spot.dataset["part"] = "action-spot";
  const input = document.createElement("input");
  input.placeholder = "Search";
  input.setAttribute("aria-label", "Search");
  input.dataset["part"] = "action-input";
  const grid = document.createElement("div");
  grid.className = "grid";
  const foot = document.createElement("div");
  foot.className = "foot";
  foot.textContent = "Arrows pick, Enter adds, Esc closes";
  const title = document.createElement("div");
  title.className = "title";
  title.append(Object.assign(document.createElement("b"), { textContent: opts.title }), Object.assign(document.createElement("span"), { textContent: "drag here to move the spot" }));
  const ask = document.createElement("div");
  ask.className = "find";
  ask.innerHTML = iconSvg("search");
  ask.append(input);
  box.append(title, ask, grid, foot);
  document.body.appendChild(spot);
  document.body.appendChild(box);
  // the insert point: the header drags the popup AND it (same offset)
  const ins = { x: opts.screenX, y: opts.screenY };
  const mark = () => {
    spot.style.left = `${ins.x}px`;
    spot.style.top = `${ins.y}px`;
  };
  mark();
  title.addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const sx = e.clientX, sy = e.clientY;
    const bx = box.offsetLeft, by = box.offsetTop, ix = ins.x, iy = ins.y;
    box.classList.add("dragging");
    const mv = (ev) => {
      const dx = ev.clientX - sx, dy = ev.clientY - sy;
      box.style.left = `${bx + dx}px`;
      box.style.top = `${by + dy}px`;
      ins.x = ix + dx;
      ins.y = iy + dy;
      mark();
    };
    const up = () => {
      box.classList.remove("dragging");
      window.removeEventListener("mousemove", mv);
      window.removeEventListener("mouseup", up);
      opts.onMove?.(ins.x, ins.y);
      input.focus();
    };
    window.addEventListener("mousemove", mv);
    window.addEventListener("mouseup", up);
  });

  const away = (e) => {
    if (!box.contains(e.target)) vm.close();
  };
  document.addEventListener("mousedown", away, true);
  // the grid is the view of the tiles and the chosen one
  const stop = view(grid, vm, draw);
  // the popup is gone when it is done
  const gone = view(box, vm, (el) => {
    if (!vm.done.value) return;
    el.remove();
    spot.remove();
    document.removeEventListener("mousedown", away, true);
  });
  vm.own(stop);
  vm.own(gone);
  input.addEventListener("input", () => vm.type(input.value));
  input.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      vm.close();
    } else if (e.key === "Enter") {
      e.preventDefault();
      vm.go();
    } else if (vm.arrow(e.key, drawnCells(grid))) e.preventDefault();
  });
  input.focus();
  return () => vm.close();
}

/** The tiles' drawn grid positions (rows by their top, columns by their left). */
const drawnCells = (grid) => {
  const els = [...grid.querySelectorAll(".tile")];
  const tops = [...new Set(els.map((x) => x.offsetTop))].sort((a, b) => a - b);
  return els.map((x) => {
    const row = tops.indexOf(x.offsetTop);
    const col = els.filter((y) => y.offsetTop === x.offsetTop && y.offsetLeft < x.offsetLeft).length;
    return { row, col };
  });
};

/** Draw the tiles of `vm` into `grid`, section by section, the chosen one marked. */
function draw(grid, vm) {
  const sel = vm.selected.value;
  const parts = [];
  let i = 0;
  for (const section of SECTIONS) {
    const these = vm.tiles.value.filter((t) => t.section === section);
    if (these.length === 0) continue;
    const h = document.createElement("div");
    h.className = "sect";
    h.textContent = SECTION_TITLE[section];
    const row = document.createElement("div");
    row.className = "row";
    for (const t of these) {
      const el = document.createElement("div");
      el.className = "tile" + (i++ === sel ? " sel" : "");
      el.dataset["section"] = section;
      el.dataset["kind"] = t.pick.kind;
      el.dataset["part"] = `tile:${t.pick.kind}`;
      el.innerHTML = `<span class="pic">${iconSvg(t.icon)}</span><span class="lb"></span><span class="ht"></span>`;
      el.children[1].textContent = t.label;
      el.children[1].dataset["part"] = "tile-label";
      el.children[2].textContent = t.hint;
      el.title = t.hint ? `${t.label} — ${t.hint}` : t.label;
      el.addEventListener("mousedown", (e) => {
        e.preventDefault();
        vm.pick(t);
      });
      row.appendChild(el);
    }
    parts.push(h, row);
  }
  if (parts.length === 0) parts.push(Object.assign(document.createElement("p"), { className: "none", textContent: `Nothing is called "${vm.query.value.trim()}"` }));
  grid.replaceChildren(...parts);
  grid.querySelector(".tile.sel")?.scrollIntoView({ block: "nearest" });
}
