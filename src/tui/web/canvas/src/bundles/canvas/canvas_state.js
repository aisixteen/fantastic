// THE CANVAS PAGE'S STATE (#923): the logic of `canvas.js` as pure functions. Inputs (the canvas's
// `state` reply and its events, the agents list's picks, clicks and keys, the pane's size) go in;
// display state (flags, strings, lists, rects, the calls to send) comes out. No DOM, no socket:
// `canvas.js` reads its inputs off the page, calls these and binds what they return.

import { exactLine } from "./action_popup.js";
import { sublineOf } from "../../client/face.js";
import { MOBILE_MAX_WIDTH, layoutFor, ordered } from "./layout.js";
import { SWITCH_H, VIEW_MODES, cameraAfterCol, effectiveMode, fitRect, fitTarget, guestKey } from "./view_mode.js";
import { nameOf } from "../files/paths.js";

// ─── the wire ─────────────────────────────────────────────────────

const num = (v, d) => (typeof v === "number" && Number.isFinite(v) ? v : d);
const text = (v, d) => (typeof v === "string" ? v : d);
const obj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

/** A cell off the wire, every field defaulted (null: not a cell). */
export function cellOf(raw) {
  const r = raw;
  if (r === null || typeof r !== "object" || typeof r["id"] !== "string" || r["id"] === "") return null;
  const p = (r["place"] ?? {});
  return {
    id: r["id"],
    display_name: text(r["display_name"], ""),
    handler_module: text(r["handler_module"], ""),
    has_renderer: r["has_renderer"] === true,
    delete_lock: r["delete_lock"] === true,
    place: {
      x: num(p["x"], 0),
      y: num(p["y"], 0),
      w: num(p["w"], 480),
      h: num(p["h"], 320),
      hidden: p["hidden"] === true,
      min: p["min"] === true,
      max: p["max"] === true,
    },
  };
}

/** The canvas's `state` reply, every field defaulted; a refusal is thrown. */
export function stateOf(raw, canvas) {
  const r = raw;
  if (r === null || typeof r !== "object") throw new Error(`the canvas ${canvas} answered no state`);
  if (typeof r["error"] === "string") throw new Error(`the canvas ${canvas} refused its state: ${r["error"]}`);
  return {
    canvas: text(r["canvas"], canvas),
    display_name: text(r["display_name"], canvas),
    cells: (Array.isArray(r["cells"]) ? r["cells"] : []).map(cellOf).filter((c) => c !== null),
    order: (Array.isArray(r["order"]) ? r["order"] : []).filter((x) => typeof x === "string"),
    terminal_renderer: text(r["terminal_renderer"], "auto"),
  };
}

/** The canvas's `presets` reply (null: none, or a refusal). */
export function presetsOf(raw) {
  const r = raw;
  if (r === null || typeof r !== "object" || typeof r["error"] === "string") return null;
  const rec = r["records"];
  return {
    ...(obj(rec) && obj(rec["terminal"]) && obj(rec["file"])
      ? { records: { terminal: rec["terminal"], file: rec["file"], ...(obj(rec["group"]) ? { group: rec["group"] } : {}) } }
      : {}),
    ...(typeof r["sidebar"] === "string" ? { sidebar: r["sidebar"] } : {}),
    ...(typeof r["programs"] === "string" ? { programs: r["programs"] } : {}),
  };
}

/** The record a new view group is made from: the presets' `group` (null: none). */
export const groupPresetOf = (p) => p?.records?.group ?? null;

// ─── the model: the canvas as its state and events say, and fit's pick ───

/** The model before any state: no cell, the `auto` terminal, no file opened. */
export const EMPTY = { cells: new Map(), order: [], terminal: "auto", picked: null, docked: new Map(), opened: null };

/** The model a `state` reply gives; fit's pick is `picked` and the opened file `opened` (a state reply changes neither,
 *  but an opened file whose view is not in the reply is opened no more). */
export const modelOf = (s, picked, docked = EMPTY.docked, opened = null) => {
  const cells = new Map(s.cells.map((c) => [c.id, c]));
  return { cells, order: s.order, terminal: s.terminal_renderer, picked, docked, opened: stillOpened(cells, opened) };
};

// ─── a file opened (#1374) ────────────────────────────────────────
//
// `opened` is the file the person opened from a chat's Open button or from the file list, as the
// page remembers it (never stored): {id, path, beside, before, among, at, showed, line?}. `id` is the view cell
// that shows it, `path` its project path, `before` what the pane showed at the click ({picked,
// camera}), `among` and `at` the files of the card it was opened from and its place among them.
// `beside`: it was opened from a chat, so a wide pane shows it beside that chat. `showed`: the views that
// were made or shown for it and the files opened in its place before it (`how.fresh`): under 768px they
// stay out of the column's dock, and Back hides them again, so the column is as it was. `line`: the line it
// was asked at (`run.py:42`); absent: none.

/** The pane width from which a file opened from a chat stands beside the chat; in a narrower pane it stands in the
 *  chat's place. The page's one breakpoint (`MOBILE_MAX_WIDTH`), applied to the pane: each of the two gets half of it. */
export const BESIDE_MIN_WIDTH = MOBILE_MAX_WIDTH;

/** `opened` while its view is a cell that is not hidden; null once it is not. */
export const stillOpened = (cells, opened) => (opened === null || cells.get(opened.id)?.place.hidden === false ? opened : null);

/** The `opened` of a model whose cells became `cells` (nothing for a model that holds none). */
const openedIn = (m, cells) => (m.opened === null || m.opened === undefined ? {} : { opened: stillOpened(cells, m.opened) });

/** The `line` of `o` when it is one (counted from 1), as a part of another object; nothing else is a line. */
const lineOf = (o) => (Number.isInteger(o.line) && o.line > 0 ? { line: o.line } : {});

/** The model with the view `id` of file `path` opened: what the pane showed before stays what it was at the first
 *  open (`before` is used when none is open). `how` is {beside, among, line, fresh}. */
export function openedOf(m, id, path, how, before) {
  const among = Array.isArray(how.among) && how.among.includes(path) ? how.among : [path];
  const had = m.opened?.showed ?? [];
  const showed = how.fresh === true && !had.includes(id) ? [...had, id] : had;
  return { ...m, opened: { id, path, beside: how.beside === true, before: m.opened?.before ?? before, among, at: among.indexOf(path), showed, ...lineOf(how) } };
}

/** The mark of the browser history's entry that stands for an opened file (its `state`). */
export const FILE_ENTRY = "fantasticFile";

/** ONE HISTORY ENTRY WHILE A FILE IS OPEN: what the page does to the browser's history when a file is `open` or not and
 *  the history stands on a file's entry or not (`onEntry`): `push` one when a file opened, step `back` off it when the
 *  file was closed by the page (its Back button, a pick elsewhere) or none is open on it (after a reload, a step
 *  forward), so no dead entry is left; null: they agree. */
export const historyStep = (open, onEntry) => (open && !onEntry ? "push" : !open && onEntry ? "back" : null);

/** The browser stepped in its history by itself (`popstate`): off the file's entry while a file is open is the
 *  browser's own Back, which closes the file (`close`); anything else is put right as `historyStep` says. */
export const poppedStep = (open, onEntry) => (open && !onEntry ? "close" : historyStep(open, onEntry));

/** What the opened file's preview is told of it (`files_vm.js` `navOf`): its path, its place among its card's files and the
 *  line it was asked at. A new object each time a file is opened: the same line asked for again is shown again. */
export const openedBar = (op) => (op === null ? null : { path: op.path, among: op.among, at: op.at, ...lineOf(op) });

/** What a renderer asked the page to open (`ctx.page.open({path, dir?, among?, line?})`): a folder to show in the file
 *  list (`dir`), or a file to open beside the chat with the files it is one of and the line to show. */
export const pathAsk = (t) => (t.dir === true ? { dir: t.path } : { file: t.path, how: { beside: true, among: Array.isArray(t.among) ? t.among.filter((p) => typeof p === "string") : [], ...lineOf(t) } });

/** THE PAGE HOST'S OPEN (`RenderersOptions.open`): a path is the canvas page's own to open (`path`), an agent the
 *  entrypoint's (`agent`: at its URL; absent: this page opens none). */
export const hostOpenOf = (agent, path) => (target) => {
  if (typeof target !== "string") return path(target);
  if (agent === undefined) throw new Error("ctx.page.open: no mounter took it, and this page host opens no agent");
  return agent(target);
};

/** THE VIEW A CARD'S SMALL PICTURES ARE READ THROUGH (`ctx.page.picture`): the `create` of a folder view of project
 *  folder `dir`, from the presets' `file` record; null with no presets. The canvas places it; the page hides it. */
export const readerMake = (records, dir) => (records?.file === undefined ? null : { type: "create", record: fileRecord(records.file, "dir", dir) });

/** Back from the opened file: the model with none opened and fit's pick as it was before (null: none is open).
 *  `tidy` (the column view under 768px): the views shown for it are hidden again, so the column is as it was. */
export function closedOf(m, tidy = false) {
  if (m.opened === null) return null;
  const cells = new Map(m.cells);
  for (const id of tidy ? m.opened.showed : []) if (cells.has(id)) cells.set(id, { ...cells.get(id), place: { ...cells.get(id).place, hidden: true } });
  return { ...m, cells, opened: null, picked: m.opened.before.picked };
}

/** The canvas's event `p` applied to `m` (`frame`, `redraw`, `drop`, `canvas`; any other is nothing). */
export function heard(m, p) {
  const none = { model: m, draw: false, remount: null };
  switch (p["type"]) {
    case "frame": {
      const c = cellOf(p["cell"]);
      if (c === null) return none;
      const cells = new Map(m.cells).set(c.id, c);
      const order = m.order.includes(c.id) ? m.order : [...m.order, c.id];
      return { model: { ...m, cells, order, ...openedIn(m, cells) }, draw: true, remount: null };
    }
    case "redraw": {
      const id = p["id"];
      if (typeof id !== "string") return none;
      // a renderer that came after its frame was drawn: the frame is made again, now with it
      const c = m.cells.get(id);
      if (c !== undefined && !c.has_renderer) return { model: { ...m, cells: new Map(m.cells).set(id, { ...c, has_renderer: true }) }, draw: true, remount: null };
      return { model: m, draw: false, remount: id };
    }
    case "drop": {
      const id = p["id"];
      if (typeof id !== "string") return none;
      const cells = new Map(m.cells);
      cells.delete(id);
      return { model: { ...m, cells, order: m.order.filter((x) => x !== id), picked: m.picked === id ? null : m.picked, ...openedIn(m, cells) }, draw: true, remount: null };
    }
    case "canvas": {
      const next = { ...m };
      if (Array.isArray(p["order"])) next.order = p["order"].filter((x) => typeof x === "string");
      if (typeof p["terminal_renderer"] === "string") next.terminal = p["terminal_renderer"];
      return { model: next, draw: true, remount: null };
    }
    default:
      return none;
  }
}

/** A pick col draws under 768px (#1288): an agent that is no cell of this canvas (a guest) opens as the column. */
const colGuest = (m, id) => id !== null && !m.cells.has(id);

/** The agents list picked `id` for fit: the next model, drawn again when it changed and fit shows it,
 *  or, under 768px (`narrow`), col shows it or showed the pick before (a guest opens as the column, #1288). */
export function fitPicked(m, id, mode, narrow = false) {
  if (m.picked === id) return { model: m, draw: false };
  const col = mode === "col" && narrow && (colGuest(m, id) || colGuest(m, m.picked));
  return { model: { ...m, picked: id }, draw: mode === "fit" || col };
}

/** What a delete of `id` (Shift+✕, the head's menu) does: a locked cell is refused with the toast's
 *  text; otherwise the delete is sent, and a deleted guest that fit picked is picked no more. */
export function deleted(m, id, mode, narrow = false) {
  if (m.cells.get(id)?.delete_lock === true) return { refuse: `✕ ${id} is locked — unlock it to delete` };
  if (m.cells.has(id) || m.picked !== id) return { model: m, draw: false };
  return { model: { ...m, picked: null }, draw: mode === "fit" || (mode === "col" && narrow) };
}

/** The cell viewed full (maximized and shown), if any: the first in the cells' own order. */
export const fullCell = (m) => [...m.cells.values()].find((c) => c.place.max && !c.place.hidden);

/** The agent the page shows: the one fit fills the pane with, else the cell viewed full, else the canvas. */
export const viewedOf = (m, fitShown, canvas) => fitShown ?? fullCell(m)?.id ?? canvas;

/** The cell Esc returns from full view (null: Esc does nothing): none in fit, with the action popup open, or while typing. */
export function escapes(m, mode, popupOpen, typing) {
  const full = fullCell(m);
  if (full === undefined || mode === "fit" || popupOpen || typing) return null;
  return full.id;
}

// ─── the frame's head ─────────────────────────────────────────────

/** A cell's title: its display name, else its id. */
export const titleOf = (c) => (c.display_name !== "" ? c.display_name : c.id);

/** Cell `c` with the name and the kind its agent says of itself (`r`, its reflect): a guest is no cell of this canvas, so
 *  its record here holds neither. */
export function namedBy(c, r) {
  if (c.handler_module !== "" || r === undefined) return c;
  return { ...c, display_name: r.display_name, handler_module: r.handler_module };
}

/** What a frame's head shows: the name (its tip is the id when they differ), the line under it, how the agent does
 *  (`said`: what its view says of itself, `ctx.page.head`) and the lock. */
export function headOf(c, said = undefined) {
  const title = titleOf(c);
  const locked = c.delete_lock;
  return {
    name: title,
    tip: title === c.id ? "" : c.id,
    sub: sublineOf(c.handler_module, said),
    state: said?.state ?? "",
    chat: said?.chat === true || c.handler_module === "ai_chat.tools",
    locked,
    lockTitle: locked ? "unlock (allow delete)" : "lock (refuse delete)",
  };
}

/** The head of agent `id`'s leaf in a dock: `headOf` with its kind, by the first of `maps` (id -> cell) that knows it, else
 *  its id alone. */
export function leafHead(maps, id, said) {
  const c = maps.map((m) => m.get(id)).find((x) => x !== undefined);
  return c === undefined ? { name: id, sub: "", state: "", chat: false, handler: "" } : { ...headOf(c, said), robot: said?.robot, mood: said?.mood, handler: c.handler_module };
}

/** Whether a press on the "add here" button adds: its second one (`detail`, two taps as on the bare canvas), or one by
 *  the keyboard (0). */
export const addsAt = (detail) => detail === 0 || detail === 2;

/** Where the column view starts: under the view switch (`SWITCH_H`) where the page has lists, else (#1366) at the top. */
export const columnsTop = (lists) => (lists ? SWITCH_H : 0);

/** An agent the list selected that is no cell of this canvas: drawn in fit, and under 768px in col as the column (#1288). */
export const guestOf = (id) => ({ id, display_name: "", handler_module: "", has_renderer: true, delete_lock: false, place: { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false } });

/** The key `id`'s renderer is mounted under: its own id for a cell, `guest:<id>` for a guest. */
export const keyOf = (m, id) => (m.cells.has(id) ? id : guestKey(id));

/** The frame of `id`, mounted under `key`, leaves the drawing because its agent went: its cell is no
 *  longer the canvas's. A cell fit does not show, a hidden one or a guest only leaves the page (#1327). */
export const wentWith = (m, id, key) => key === id && !m.cells.has(id);

/** A drawn frame is made again: its key changed, its renderer came or went, or the name a name-only frame shows changed. */
export const remade = (was, wasKey, now, key) =>
  wasKey !== key || was.has_renderer !== now.has_renderer || (!now.has_renderer && titleOf(was) !== titleOf(now));

// ─── the drawing ──────────────────────────────────────────────────

/** The cells the canvas shows now (`shown`, their ids), and which of them came since the last drawing, whose `shown`
 *  is `before` (null: there was none, and nothing came). A frame made for a cell that was shown already (fit shows
 *  another agent, the view is switched) is no cell that came. */
export const cellsCame = (before, cells) => {
  const shown = new Set([...cells.values()].filter((c) => !c.place.hidden).map((c) => c.id));
  return { shown, came: new Set([...shown].filter((id) => before !== null && !before.has(id))) };
};

/** The head controls a frame shows pressed (`aria-pressed`), as the plan says: minimized, viewed full. The page's state of the frame, said where a test reads it (#921). */
export const pressedOf = (v) => [
  ["min", v.minimized],
  ["max", v.full],
];

/** The drawing of `m` in `mode`, the pane `pane` px. The view switch lies over the end of a filling view's head. */
export function planOf(m, mode, pane, narrow = false) {
  const ids = ordered(m.order, m.cells.keys());
  const cell = (id) => m.cells.get(id);
  // a docked cell is drawn by its group (#1099), never as a frame of its own
  const shown = ids.filter((id) => cell(id).place.hidden !== true && !m.docked.has(id));
  // FIT (#905): the picked agent (else the first shown cell) alone, sized to the pane; no cell here: a guest. A docked pick is its group.
  // COL UNDER 768PX (#1288, `narrow`): a picked guest (a team agent that is no cell of this canvas) opens as the
  // column, drawn as fit draws it; a picked cell, or none, or a wide tab, leaves col its dock of the shown cells.
  const pick = m.picked === null ? null : (m.docked.get(m.picked) ?? m.picked);
  const fitId = mode === "fit" ? fitTarget(pick, shown) : mode === "col" && narrow && colGuest(m, pick) ? pick : null;
  // A FILE OPENED (#1374). In fit it stands BESIDE what fit shows when it was opened from a chat and the pane is wide
  // enough for two (`besideId`); else it is drawn OVER what fit shows (`overId`), in its place. Under 768px it is drawn
  // over the column (the picked guest, or the dock of the cells). What it is drawn over stays mounted under it (its
  // frame `covered`, the dock as it is), so Back finds the chat as it was: its place, its draft, nothing read again.
  // Fit's own pick (a file opened from the list) is drawn as before, and outside these it is a cell like any other.
  const op = m.opened === null || m.opened === undefined ? null : (m.docked.get(m.opened.id) ?? m.opened.id);
  let besideId = null;
  let overId = null;
  if (op !== null && shown.includes(op) && op !== fitId) {
    if (mode === "fit") {
      if (m.opened.beside && pane.width >= BESIDE_MIN_WIDTH) besideId = op;
      else overId = op;
    } else if (mode === "col" && narrow) overId = op;
  }
  const extra = besideId ?? overId;
  // the views shown for the opened file are no columns of the dock it is drawn over: the dock stays as it was
  const showed = overId !== null ? m.opened.showed : [];
  const known = new Map(m.cells);
  if (fitId !== null && !known.has(fitId)) known.set(fitId, guestOf(fitId));
  // VIEWED FULL: one maximized shown cell fills the page (not in fit)
  const fullId = fitId ?? (mode === "fit" ? null : (shown.find((id) => cell(id).place.max) ?? null));
  const members = fullId !== null ? [fullId] : shown;
  const layout = mode === "col" ? "column" : "free";
  // col with nothing viewed full is one dock of every shown cell (`dock_page.js`): no frames
  const asDock = layout === "column" && fullId === null;
  const free = {};
  for (const id of ids) {
    const p = cell(id).place;
    free[id] = { x: p.x, y: p.y, width: p.w, height: p.h };
  }
  if (fitId !== null) free[fitId] = fitRect(pane.width, pane.height);
  // the two share the pane's width in halves: the chat the left one, the file the right one
  if (besideId !== null) {
    const all = free[fitId];
    const left = Math.floor(all.width / 2);
    free[fitId] = { ...all, width: left };
    free[besideId] = { ...all, x: all.x + left, width: all.width - left };
  }
  if (overId !== null) free[overId] = fitRect(pane.width, pane.height);
  const mins = new Set(shown.filter((id) => cell(id).place.min));
  const rects = free;
  // the opened file's frame is the last one: on top of what it is drawn over
  const drawn = [...(asDock ? [] : members).filter((id) => id !== extra), ...(extra !== null ? [extra] : [])];
  const frames = drawn.map((id) => {
    const c = known.get(id);
    return {
      id,
      cell: c,
      key: keyOf(m, id),
      rect: rects[id],
      minimized: fullId === null && mins.has(id) && id !== extra,
      full: id === fullId && fitId === null,
      max: id === fullId ? "⤡" : "⤢",
      covered: overId !== null && id !== overId,
    };
  });
  const viewedFull = fullId !== null && fitId === null;
  return {
    mode,
    layout,
    fitId,
    besideId,
    overId,
    fullId,
    frames,
    rects,
    dock: asDock ? shown.filter((id) => id !== overId && !showed.includes(id)) : null,
    fullView: viewedFull,
    fit: fitId !== null || overId !== null,
    hash: viewedFull ? `#${encodeURIComponent(fullId)}` : "",
    hint: viewedFull ? titleOf(cell(fullId)) : null,
  };
}

/** The view switch's buttons: the pressed one, whether the strip is offered (not under 768px, and not on a canvas with
 *  no lists beside it, `lists`), and the canvas's `data-view`. */
export function switchOf(chosen, width, lists = true) {
  const pressed = Object.fromEntries(VIEW_MODES.map((v) => [v, v === chosen]));
  return { pressed, hidden: !lists || layoutFor(width) === "column", view: effectiveMode(chosen, width) };
}

/** The sidebar is hidden until mounted, and under 768px (the canvas edge to edge) unless the person
 *  opened it there (`open`, #1288): then it is drawn over the column, never beside it. */
export const sideHidden = (mounted, width, open = false) => !mounted || (layoutFor(width) === "column" && !open);

/** THE SIDEBAR UNDER 768PX (#1288): the page draws it over the column (`over`), opened and closed by its own
 *  button (shown only there, once the sidebar is mounted, `pressed` while it is open), so its lists stay
 *  reachable at any width, on any pointer, while the canvas stays edge to edge. While they are open what is beside
 *  them is covered (`scrim`): a press there closes them. */
export function sideOverlayOf(mounted, width, open) {
  const over = layoutFor(width) === "column";
  return { over, scrim: mounted && over && open, button: { hidden: !mounted || !over, pressed: over && open } };
}

/** What the lists' button is called, with `n` questions open to the person. */
export const listsLabel = (n) => (n === 0 ? "kernels and agents" : `kernels and agents, ${n} open ${n === 1 ? "question" : "questions"}`);

// ─── the camera ───────────────────────────────────────────────────

export const ZOOM_MIN = 0.1;
export const ZOOM_MAX = 5;
export const ZOOM_LERP = 0.72;

/** The zoom a wheel turn of `deltaY` aims at from `target`: 5% a notch, within ZOOM_MIN..ZOOM_MAX, snapped to 1 near or across it. */
export function wheelZoom(target, deltaY) {
  const factor = deltaY > 0 ? 0.95 : 1.05;
  const next = Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, target * factor));
  return Math.abs(next - 1) < 0.02 || (target - 1) * (next - 1) < 0 ? 1 : next;
}

/** One animation step of the zoom from `z` toward `target` (the target itself once within 0.0005). */
export function zoomStep(z, target) {
  const next = z + (target - z) * ZOOM_LERP;
  return Math.abs(target - next) < 0.0005 ? target : next;
}

/** The camera when the layout goes from `prev` to `next`: col keeps what spatial held (`before`) and
 *  starts at its top; leaving col gives it back. `zoom` is the zoom the wheel aims at from then (null: unchanged). */
export function layoutCamera(prev, next, view, before) {
  if (next === prev) return { view, before, zoom: null };
  if (next === "column") return { view: { ...view, oy: 0 }, before: { ...view }, zoom: null };
  if (prev === "column") {
    const back = cameraAfterCol(before);
    return { view: back, before: null, zoom: back.z };
  }
  return { view, before, zoom: null };
}

/** The camera that centres `r` in the pane at zoom `z`. */
export const centreOn = (r, pane, z) => ({
  ox: pane.width / 2 - (r.x + r.width / 2) * z,
  oy: pane.height / 2 - (r.y + r.height / 2) * z,
});

/** Under this zoom a cell's text cannot be read: each cell is a card that says who it is and how it does (#1366). */
export const FAR = 0.46;

/** The room kept round a cell the camera goes to, px. */
export const REVEAL_PAD = 24;

// how far one side moves so that `at..at+size` stands inside `pane` with the pad: not at all when it does already; a
// cell larger than the pane shows its start
const nudge = (at, size, pane) => {
  const end = pane - REVEAL_PAD;
  if (size > pane - 2 * REVEAL_PAD || at < REVEAL_PAD) return REVEAL_PAD - at;
  return at + size > end ? end - at - size : 0;
};

/** The camera that shows `r` in the pane: moved only as far as needed. From far away, where a cell is a card, it is
 *  brought to its own size in the middle. */
export function revealed(r, pane, cam) {
  if (cam.z < FAR) return { z: 1, ...centreOn(r, pane, 1) };
  return {
    z: cam.z,
    ox: cam.ox + nudge(r.x * cam.z + cam.ox, r.width * cam.z, pane.width),
    oy: cam.oy + nudge(r.y * cam.z + cam.oy, r.height * cam.z, pane.height),
  };
}

/** The camera after the browser scrolled the pane by (x, y) to a field of the cell at `r` (absent: of none): it moves
 *  so far, and on until the whole cell is seen when the pane has room for it. */
export function followed(r, pane, cam, x, y) {
  const to = { ...cam, ox: cam.ox - x, oy: cam.oy - y };
  const room = (size, of) => size * cam.z <= of - 2 * REVEAL_PAD;
  return r && cam.z >= FAR && room(r.width, pane.width) && room(r.height, pane.height) ? revealed(r, pane, to) : to;
}

/** The dots of the free canvas at camera `c`: the step between two of them (40px of the canvas, doubled or halved so it
 *  stays 28 to 56px on the screen) and where the first stands. */
export function gridOf(c) {
  let step = 40 * c.z;
  while (step < 28) step *= 2;
  while (step >= 56) step /= 2;
  const mod = (v) => ((v % step) + step) % step;
  return { step, x: mod(c.ox), y: mod(c.oy) };
}

/** THE NEXT QUESTION (#1260): of the agents that ask (`heads`: id -> {state, since}), the longest waiting first, the one
 *  after `at`, from the first again; null: nobody asks. */
export function nextAsker(heads, at) {
  const asking = [...heads].filter(([, h]) => h.state === "asks").sort((a, b) => (a[1].since ?? 0) - (b[1].since ?? 0));
  if (asking.length === 0) return null;
  return asking[(asking.findIndex(([id]) => id === at) + 1) % asking.length][0];
}

/** The key that goes to the next question: Alt+N (Option+N on a Mac), but in a terminal, whose key it is. */
export const isNextKey = (e, inTerminal) => e.altKey && !e.metaKey && !e.ctrlKey && e.code === "KeyN" && !inTerminal;

/** The head menu's top-left: at the click, kept 4px inside the window. */
export const menuAt = (x, y, menu, win) => ({
  left: Math.max(0, Math.min(x, win.width - menu.width - 4)),
  top: Math.max(0, Math.min(y, win.height - menu.height - 4)),
});

// ─── the agents list (bus topic `sidebar`) ────────────────────────

/** What the list was last told when fit had nothing to show. */
export const NOTHING = "\u0000";

/** What the list is told fit shows when fit was not picked from it: `selected` (null: nothing to say) and
 *  what it was told since. `fitShown` is the id fit fills the pane with (null: fit draws no frame). */
export function listTold(m, fitShown, fit, told) {
  if (m.picked !== null) return { selected: null, told };
  // fit has nothing to show (a canvas with no cell): the list selects its first agent
  if (fitShown === null) return fit && told !== NOTHING ? { selected: "", told: NOTHING } : { selected: null, told };
  if (fitShown === "" || fitShown === told) return { selected: null, told };
  return { selected: fitShown, told: fitShown };
}

/** Under 768px col draws the cells as one dock (#1288) and fit shows none: at the start (the list was told nothing
 *  yet) the list is told the dock's first cell, as it is told the cell fit shows (null: nothing of the kind). */
export const dockShown = (plan, narrow, told) =>
  narrow && plan.mode === "col" && plan.dock !== null && plan.dock.length > 0 && told === "" ? plan.dock[0] : null;

// ─── revealing an agent (the file tree's moveTo / view) ───────────

/** The tree's `moveTo(id)`: fit picks it; elsewhere the camera centres its drawn rect (its own when not drawn). */
export function moveToOf(m, mode, id, drawn) {
  if (mode === "fit") return { kind: "pick", id };
  // a docked agent is shown by its group
  id = m.docked.get(id) ?? id;
  const c = m.cells.get(id);
  if (c === undefined) return { kind: "none" };
  return { kind: "centre", id, show: c.place.hidden, rect: drawn[id] ?? { x: c.place.x, y: c.place.y, width: c.place.w, height: c.place.h } };
}

/** The tree's `view(id, focus)`: a focus or fit is `moveTo`; otherwise the cell is viewed full. */
export function viewOf(m, mode, id, focus, drawn) {
  if (focus || mode === "fit") return moveToOf(m, mode, id, drawn);
  const c = m.cells.get(id);
  if (c === undefined) return { kind: "none" };
  return { kind: "full", id, show: c.place.hidden, max: !c.place.max };
}

// ─── making agents (the action popup, a drop) ─────────────────────

/** The file agent a dropped project file or folder becomes: the presets' `file` record
 *  (its bridge and its line there), with the view, path and name the drop says. */
export const fileRecord = (preset, kind, path) => ({
  ...preset,
  view: kind === "dir" ? "folder" : "file",
  path: path === "" ? "." : path,
  display_name: path === "" ? "project" : nameOf(path),
});

/** The cells named as the view of project path `path` is: their own `reflect` says which shows it. */
export const namedAs = (m, path) => [...m.cells.values()].filter((c) => c.display_name === fileRecord({}, "", path).display_name).map((c) => c.id);

/** A file agent whose `reflect` is `r` shows the file or folder `it`. */
export const showsItem = (r, it) => {
  const want = fileRecord({}, it.kind, it.path);
  return r?.["kind"] === want.view && r?.["path"] === want.path;
};

/** The slot a dropped item takes around the drop point (#134): the largest cell the tree opens. */
export const DROP_SLOT = { width: 520, height: 560 };

/** No presets: nothing to make. */
export const NO_PRESETS = "✕ the canvas gave no presets: nothing to make";

/** A made frame's `meta`: at world point `w`, rounded, `size` big. */
export const placeAt = (w, size) => ({ x: Math.round(w.x), y: Math.round(w.y), w: size.w, h: size.h });

/** The pick `p` at world point `w`, with the presets' records. */
export function makeOf(p, w, records) {
  if (p.kind === "bundle") return { payload: { type: "spawn", bundle: p.starter, meta: placeAt(w, { w: 480, h: 360 }) }, argv: null };
  if (p.kind === "mcp") return { kind: "mcp" };
  if (records === undefined) return { refuse: NO_PRESETS };
  if (p.kind === "terminal") return { payload: { type: "create", record: { ...records.terminal }, meta: placeAt(w, { w: 480, h: 320 }) }, argv: [] };
  // a CODING AGENT: the human's own program in a terminal (its exec agent runs EXACTLY that line)
  if (p.kind === "coding") return { payload: { type: "create", record: { ...records.terminal, display_name: p.name, allowed: [exactLine([p.path])] }, meta: placeAt(w, { w: 760, h: 480 }) }, argv: [p.path] };
  return { payload: { type: "create", record: { ...fileRecord(records.file, "dir", ""), display_name: "file tree" }, meta: placeAt(w, { w: 360, h: 560 }) }, argv: null };
}

/** The MCP connector the answer makes (null: no endpoint, nothing made); trimmed. */
export function mcpMake(url) {
  const u = url?.trim();
  if (u === undefined || u === "") return null;
  return { type: "add_mcp", url: u };
}

/** The steps of a landing (a drop, the list's open button), asking the canvas for its presets
 * only when something lands: a message that opens nothing costs no call. */
export async function landSteps(
  m,
  plan,
  presets,
) {
  if (plan.length === 0) return [];
  return dropSteps(m, plan, (await presets())?.records);
}

/** How far a cell made where another lies is put from it, px, and after how many of these steps the row starts again. */
const STEP_ASIDE = 32;
const STEPS_ASIDE = 10;

/** World point (x, y), moved aside while a cell of `cells` lies there (a hidden one too: it may come back): a cell made on
 *  top of another would cover it whole. */
export function besideCells(cells, x, y) {
  const at = (n) => ({ x: Math.round(x) + n * STEP_ASIDE, y: Math.round(y) + n * STEP_ASIDE });
  const lies = (p) => [...cells.values()].some((c) => Math.abs(c.place.x - p.x) < STEP_ASIDE / 2 && Math.abs(c.place.y - p.y) < STEP_ASIDE / 2);
  for (let n = 0; n < STEPS_ASIDE; n++) if (!lies(at(n))) return at(n);
  return at(cells.size % STEPS_ASIDE);
}

/** The steps a drop takes: each planned item where `dropPlan` put it. */
export function dropSteps(m, plan, records) {
  const out = [];
  for (const { item: it, x, y } of plan) {
    if (it.kind === "agent") {
      const c = m.cells.get(it.id);
      if (c === undefined) out.push({ kind: "say", text: `${it.id} is not on this canvas` });
      else out.push({ kind: "move", id: it.id, show: c.place.hidden, box: { x, y, w: c.place.w, h: c.place.h } });
      continue;
    }
    if (records === undefined) {
      out.push({ kind: "stop", text: NO_PRESETS });
      return out;
    }
    out.push({ kind: "make", payload: { type: "create", record: fileRecord(records.file, it.kind, it.path), meta: { ...besideCells(m.cells, x, y), w: DROP_SLOT.width, h: DROP_SLOT.height } } });
  }
  return out;
}
