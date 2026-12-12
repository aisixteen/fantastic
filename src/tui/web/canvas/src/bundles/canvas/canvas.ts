import { DEFAULT_BG_SOURCE } from "./default_bg.ts";
import { CANVAS_CSS } from "./styles.ts";
import { PROGRAMS_ARGV, codingOf, exactLine, openActionPopup, withCoding } from "./action_popup.ts";
import type { Pick, Presets } from "./action_popup.ts";
import { onMac } from "./viewer.ts";
import { createGlHost } from "./gl_host.ts";
import type { GlHost, GlPart } from "./gl_host.ts";
import { COLUMN, layoutFor, ordered, reorder, stack } from "./layout.ts";
import type { Layout, Rect } from "./layout.ts";
import { CELL_MENU, closeIntent } from "./cell_menu.ts";
import { frameControls, trackDrag } from "./frame_controls.ts";
import { SIDEBAR_TOPIC, VIEW_MODES, cameraAfterCol, columnZoom, fitRect, fitSelect, fitTarget, guestKey, pickedAfterDelete, viewSwitch } from "./view_mode.ts";
import type { ViewMode } from "./view_mode.ts";
import type { Box } from "./frame_controls.ts";
import { DRAG_MIME, boxCentre, decodeDrag, dropPlan, worldAt, zoomAbout } from "../files/drag.ts";
import { renderFileTrees, setFilesDeps } from "../files/files_deps.ts";
import { mountFiles } from "../files/files_view.ts";
import { nameOf } from "../files/paths.ts";
import { mountPreview } from "../preview/preview_view.ts";
import { mountTerminal } from "../terminal_view/terminal_view.ts";
import { installSkin, skinNow } from "../skin/apply.ts";
import { stockSkin } from "../skin/stock.ts";
import { compileSkin } from "../skin/tokens.ts";
import { Renderers } from "../../client/renderers.ts";
import type { GlFn, OpenFn, PageServices, RendererCtx } from "../../client/renderers.ts";
import type { Ws } from "../../client/ws.ts";
import type { Bus } from "../../client/bus.ts";

// THE CANVAS PAGE: one canvas, opened by URL, everything else inside it. The
// canvas AGENT (Rust, `canvas.tools`) holds the truth — its children are the
// cells, its state in `user/memory` places them — and the page draws it: the
// `state` web_call once, then the canvas's own events (`frame`, `redraw`, `drop`,
// `canvas`). Every frame control is the canvas's `web_call` (`frame_controls.ts`);
// the page holds no records, no grants, no agents. A frame's body is its agent's
// RENDERER, in a shadow root (`client/renderers.ts`); with none, the agent's name.
// The DOM, the pan / zoom, the frame and its buttons are as they were.
//
// THE PAGE'S SEMANTIC IDS (#921): an element a test needs carries `data-part="<name>"`
// (what it is) and, where it stands for an agent, `data-agent="<id>"`. A part one of a
// set keyed by a value is `<name>:<key>` (`view:fit`). The e2e driver (`e2e/src/ui/`)
// queries only these two attributes; classes stay free for styling.

/** The parts this page draws (a keyed part is its name and a colon). */
export const PARTS = [
  "canvas",
  "world",
  "view-switch",
  "view:",
  "full-hint",
  "frame",
  "frame-head",
  "frame-title",
  "frame-body",
  "grip",
  "pin",
  "lock",
  "reload",
  "min",
  "max",
  "close",
  "resize:",
  "cell-menu",
  "menu:",
] as const;

/** A frame's inner markup: its head (name, grip, pin, lock, reload, min, max, close),
 * its body (the renderer's shadow host) and a handle on each corner. */
export const frameHtml = (locked: boolean): string => `
      <div class="frame-head" data-part="frame-head">
        <span class="id" data-part="frame-title"></span>
        <span class="grip" data-part="grip" title="drag to reorder">⠿</span>
        <span class="actions">
          <span class="pin" data-part="pin" title="pin to the screen's bottom (mobile)">📌</span>
          <span class="lock ${locked ? "locked" : ""}" data-part="lock" title="${locked ? "unlock (allow delete)" : "lock (refuse delete)"}">${locked ? "🔒" : "🔓"}</span>
          <span class="reload" data-part="reload" title="reload">⟳</span>
          <span class="min" data-part="min" title="minimize to its bar (again: back)">▁</span>
          <span class="max" data-part="max" title="view full (again: back)">⤢</span>
          <span class="close" data-part="close" title="hide — the agent keeps running (Shift+×: delete it)">×</span>
        </span>
      </div>
      <div class="frame-body" data-part="frame-body"></div>
      <div class="resize-handle se" data-part="resize:se" data-corner="se"></div>
      <div class="resize-handle sw" data-part="resize:sw" data-corner="sw"></div>
      <div class="resize-handle ne" data-part="resize:ne" data-corner="ne"></div>
      <div class="resize-handle nw" data-part="resize:nw" data-corner="nw"></div>
    `;

/** A cell's placement, as the canvas keeps it. */
export interface Place {
  x: number;
  y: number;
  w: number;
  h: number;
  hidden: boolean;
  min: boolean;
  max: boolean;
  pin: boolean;
}

/** A child of the canvas, as its `state` and `frame` say. */
export interface Cell {
  id: string;
  display_name: string;
  handler_module: string;
  has_renderer: boolean;
  delete_lock: boolean;
  place: Place;
}

/** The canvas's `state` reply. */
export interface CanvasState {
  canvas: string;
  display_name: string;
  cells: Cell[];
  order: string[];
  bg: { source: string | null };
  skin: string | null;
  terminal_renderer: string;
}

const num = (v: unknown, d: number): number => (typeof v === "number" && Number.isFinite(v) ? v : d);
const text = (v: unknown, d: string): string => (typeof v === "string" ? v : d);

/** A cell off the wire, every field defaulted (null: not a cell). */
export function cellOf(raw: unknown): Cell | null {
  const r = raw as Record<string, unknown> | null;
  if (r === null || typeof r !== "object" || typeof r["id"] !== "string" || r["id"] === "") return null;
  const p = (r["place"] ?? {}) as Record<string, unknown>;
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
      pin: p["pin"] === true,
    },
  };
}

/** The canvas's `state` reply, every field defaulted; a refusal is thrown. */
export function stateOf(raw: unknown, canvas: string): CanvasState {
  const r = raw as Record<string, unknown> | null;
  if (r === null || typeof r !== "object") throw new Error(`the canvas ${canvas} answered no state`);
  if (typeof r["error"] === "string") throw new Error(`the canvas ${canvas} refused its state: ${r["error"]}`);
  const bg = (r["bg"] ?? {}) as Record<string, unknown>;
  return {
    canvas: text(r["canvas"], canvas),
    display_name: text(r["display_name"], canvas),
    cells: (Array.isArray(r["cells"]) ? r["cells"] : []).map(cellOf).filter((c): c is Cell => c !== null),
    order: (Array.isArray(r["order"]) ? r["order"] : []).filter((x): x is string => typeof x === "string"),
    bg: { source: typeof bg["source"] === "string" ? bg["source"] : null },
    skin: typeof r["skin"] === "string" ? r["skin"] : null,
    terminal_renderer: text(r["terminal_renderer"], "auto"),
  };
}

/** The background a canvas state draws: its `bg.source`, the stock one when none is set, nothing for "". */
export const bgSourceOf = (bg: { source: string | null }): string => (bg.source === null ? DEFAULT_BG_SOURCE : bg.source);

/** The file agent a dropped project file or folder becomes: the presets' `file` record
 *  (its bridge and its line there), with the view, path and name the drop says. */
export const fileRecord = (preset: Record<string, unknown>, kind: "file" | "dir", path: string): Record<string, unknown> => ({
  ...preset,
  view: kind === "dir" ? "folder" : "file",
  path: path === "" ? "." : path,
  display_name: path === "" ? "project" : nameOf(path),
});

// THE SLOT a dropped item takes around the drop point (#134): the largest cell the tree opens
const DROP_SLOT = { width: 520, height: 560 };
const BG_PART = "canvas:bg";

export interface CanvasOptions {
  ws: Ws;
  bus: Bus;
  /** the opened canvas */
  canvas: string;
  mount: HTMLElement;
  /** its first `state` */
  state: CanvasState;
  /** the page host's open (`ctx.page.open` with no mounter): an agent at its URL */
  open?: OpenFn;
}

interface Frame {
  el: HTMLElement;
  body: HTMLElement;
  cell: Cell;
  key: string; // what the renderer is mounted under: the agent's id, or `guest:<id>` for a guest
}

export async function mountCanvas(o: CanvasOptions): Promise<void> {
  const { ws, bus, mount } = o;
  const CANVAS = o.canvas;

  // ─── the canvas's state, as its events keep it ─────────────────────
  const cells = new Map<string, Cell>();
  let order: string[] = [];
  let bgState: { source: string | null } = { source: null };
  let skinName: string | null = null;
  let terminalChoice = "auto";
  const choiceEars = new Set<() => void>();
  const take = (s: CanvasState): void => {
    cells.clear();
    for (const c of s.cells) cells.set(c.id, c);
    order = s.order;
    bgState = s.bg;
    setSkin(s.skin);
    setChoice(s.terminal_renderer);
    document.title = s.display_name;
  };
  function setSkin(name: string | null): void {
    if (name === skinName) return;
    skinName = name;
    if (name === null) return;
    const stock = stockSkin(name);
    if (stock === undefined) return console.error(`[canvas] no stock skin ${name}`);
    const c = compileSkin(stock.tokens);
    if (!c.ok) return console.error(`[canvas] the skin ${name} does not compile: ${c.error}`);
    installSkin(name, c.skin);
  }
  function setChoice(v: string): void {
    if (v === terminalChoice) return;
    terminalChoice = v;
    for (const fn of [...choiceEars]) fn();
  }

  // ─── the canvas's web_call, and what a refusal says ───────────────
  const toast = (t: string): void => {
    const el = document.createElement("div");
    el.className = "canvas-toast";
    el.textContent = t;
    document.body.appendChild(el);
    setTimeout(() => el.remove(), 6000);
  };
  const ask = async (payload: Record<string, unknown>): Promise<Record<string, unknown> | null> => {
    const r = (await ws.call(CANVAS, payload)) as Record<string, unknown> | null;
    if (r !== null && typeof r === "object" && typeof r["error"] === "string") {
      toast(`✕ ${r["error"]}`);
      return null;
    }
    return r;
  };
  const send = (payload: Record<string, unknown>): void => void ask(payload);
  const controls = frameControls(send);

  // ─── THE VIEW SWITCH `fit | col | spatial` (#905): the browser's choice, kept in localStorage ───
  const store = ((): Storage | null => {
    try {
      return localStorage;
    } catch {
      return null;
    }
  })();
  let fitPicked: string | null = null; // the agent the agents list selected (null: the first one shows)
  const vs = viewSwitch(store, CANVAS, () => {
    paintSwitch();
    refit();
    draw();
  });

  // ─── DOM scaffold ───────────────────────────────────────────────
  const style = document.createElement("style");
  style.textContent = CANVAS_CSS;
  document.head.appendChild(style);
  const bg = document.createElement("canvas");
  bg.id = "bg";
  mount.appendChild(bg);
  const canvas = document.createElement("div");
  canvas.id = "canvas";
  canvas.dataset["canvas"] = CANVAS;
  canvas.dataset["agent"] = CANVAS;
  canvas.dataset["part"] = "canvas";
  const world = document.createElement("div");
  world.className = "canvas-world";
  world.dataset["part"] = "world";
  canvas.appendChild(world);
  // THE SWITCH, beside the sidebar's show/hide controls (the same strip): one button a mode
  const switchEl = document.createElement("div");
  switchEl.className = "view-switch";
  switchEl.dataset["part"] = "view-switch";
  switchEl.setAttribute("role", "group");
  switchEl.setAttribute("aria-label", "view");
  const switchBtns = new Map<ViewMode, HTMLButtonElement>();
  for (const m of VIEW_MODES) {
    const b = document.createElement("button");
    b.type = "button";
    b.dataset["mode"] = m;
    b.dataset["part"] = `view:${m}`;
    b.textContent = m;
    b.addEventListener("click", () => vs.set(m));
    switchBtns.set(m, b);
    switchEl.appendChild(b);
  }
  canvas.appendChild(switchEl);
  const paintSwitch = (): void => {
    for (const [m, b] of switchBtns) b.setAttribute("aria-pressed", String(m === vs.mode()));
    // a tab under 768px is forced to the column: the choice is kept, and not offered
    switchEl.hidden = layoutFor(innerWidth) === "column";
    canvas.dataset["view"] = vs.shown(innerWidth);
  };
  paintSwitch();
  // THE PAGE: the sidebar (kernels | agents) beside the canvas, which takes what is left
  const page = document.createElement("div");
  page.id = "page";
  const side = document.createElement("div");
  side.id = "side";
  side.hidden = true;
  page.append(side, canvas);
  mount.appendChild(page);
  // the label of an agent viewed full: "<name> · press Esc to return to the canvas"
  const fullHint = document.createElement("div");
  fullHint.className = "full-hint";
  fullHint.dataset["part"] = "full-hint";
  fullHint.hidden = true;
  const fullName = document.createElement("b");
  fullHint.append(fullName, " · press ", Object.assign(document.createElement("kbd"), { textContent: "Esc" }), " to return to the canvas");
  canvas.appendChild(fullHint);

  // ─── view: zoom + pan (DOM transform on .canvas-world; GL camera locked) ──
  const view = { z: 1, ox: 0, oy: 0 };
  let targetZ = view.z;
  const ZOOM_MIN = 0.1;
  const ZOOM_MAX = 5;
  const ZOOM_LERP = 0.72;
  let glHost: GlHost | null = null;
  let glMaking: Promise<GlHost> | null = null;
  const MOBILE_GUTTER = 0; // flat, edge to edge (owner 2026-10-12)
  let columnBottom = 0; // the column's last cell's bottom, view coordinates
  let pinnedId: string | null = null; // mobile: the cell held on the screen
  let drawnRects: Record<string, Rect> = {};
  const lockMobile = (): void => {
    if (!canvas.classList.contains("column")) return;
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    view.z = targetZ = columnZoom(w, COLUMN.width, MOBILE_GUTTER, layoutFor(innerWidth) !== "column");
    view.ox = w / 2 - (COLUMN.x + COLUMN.width / 2) * view.z;
    const pinH = pinnedId !== null ? Math.min(drawnRects[pinnedId]?.height ?? 320, h * 0.5) * view.z + 16 : 0;
    const low = Math.min(0, h - pinH - (columnBottom + COLUMN.gap) * view.z);
    view.oy = Math.max(low, Math.min(0, view.oy));
  };
  const applyView = (): void => {
    lockMobile();
    // WHOLE PIXELS (owner 2026-10-13, the flicker)
    world.style.transform = `translate(${Math.round(view.ox)}px, ${Math.round(view.oy)}px) scale(${view.z})`;
    glHost?.applyCamera();
    placePinned();
  };

  // The GL host (shared THREE renderer/scene) is made on the first GL part, so a
  // canvas that draws none never loads three.
  const ensureGlHost = (): Promise<GlHost> => {
    glMaking ??= createGlHost({
      bg,
      view,
      box: () => canvas.getBoundingClientRect(),
    }).then((h) => (glHost = h));
    return glMaking;
  };
  // the sidebar is drawn once it is mounted, and not in the phone-wide column (a tab under 768px draws the canvas edge to edge)
  let sideMounted = false;
  const showSide = (): void => {
    side.hidden = !sideMounted || layoutFor(innerWidth) === "column";
  };
  const refit = (): void => {
    showSide();
    paintSwitch();
    glHost?.resize();
    applyView();
    // crossing 768px switches between the column and the free canvas
    if (modeShown !== null && vs.shown(innerWidth) !== modeShown) draw();
    // fit: the agent takes the pane's new size
    else if (fitFrame !== null) applyRect(fitFrame, fitRect(canvas.clientWidth, canvas.clientHeight));
  };
  window.addEventListener("resize", refit);
  // THE CANVAS TAKES THE WIDTH THE SIDEBAR FREES: its own box changing (a column shown or hidden) refits it
  if (typeof ResizeObserver !== "undefined") {
    let width = -1;
    new ResizeObserver(() => {
      if (canvas.clientWidth === width) return;
      width = canvas.clientWidth;
      refit();
    }).observe(canvas);
  }

  // THE WORLD IS ITS OWN LAYER ONLY WHILE IT MOVES (owner 2026-10-09, the load test)
  let restTimer: ReturnType<typeof setTimeout> | undefined;
  const moving = (): void => {
    canvas.classList.add("moving");
    clearTimeout(restTimer);
    restTimer = setTimeout(() => canvas.classList.remove("moving"), 200);
  };
  let ticking = false;
  const tick = (): void => {
    ticking = false;
    if (view.z !== targetZ) {
      moving();
      const box = canvas.getBoundingClientRect();
      let nextZ = view.z + (targetZ - view.z) * ZOOM_LERP;
      if (Math.abs(targetZ - nextZ) < 0.0005) nextZ = targetZ;
      Object.assign(view, zoomAbout(view, { x: box.width / 2, y: box.height / 2 }, nextZ));
      applyView();
      zoomSoon();
    }
  };
  const zoomSoon = (): void => {
    if (ticking) return;
    ticking = true;
    requestAnimationFrame(tick);
  };
  // can the element under the pointer (or one of its boxes up to its frame) still scroll by `dy`?
  const scrollsItself = (el: Element | null, dy: number): boolean => {
    for (let e = el; e !== null && e !== canvas; e = e.parentElement) {
      if (!(e instanceof HTMLElement)) continue;
      const oy = getComputedStyle(e).overflowY;
      if ((oy === "auto" || oy === "scroll") && e.scrollHeight > e.clientHeight) {
        if (dy > 0 ? e.scrollTop + e.clientHeight < e.scrollHeight - 1 : e.scrollTop > 0) return true;
      }
      if (e.classList.contains("agent-frame")) break;
    }
    return false;
  };
  canvas.addEventListener(
    "wheel",
    (e) => {
      if (canvas.classList.contains("column")) {
        if (scrollsItself(e.target as Element, e.deltaY)) return;
        e.preventDefault();
        view.oy -= e.deltaY;
        applyView();
        return;
      }
      if ((e.target as Element).closest(".agent-frame")) return;
      e.preventDefault();
      const factor = e.deltaY > 0 ? 0.95 : 1.05;
      const next = Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, targetZ * factor));
      // BACK TO 1 EXACTLY (owner 2026-10-13, the flicker)
      targetZ = Math.abs(next - 1) < 0.02 || (targetZ - 1) * (next - 1) < 0 ? 1 : next;
      zoomSoon();
    },
    { passive: false },
  );
  let touchY: number | null = null;
  canvas.addEventListener("touchstart", (e) => {
    touchY = e.touches.length === 1 && !(e.target as Element).closest(".grip") ? e.touches[0]!.clientY : null;
  }, { passive: true });
  canvas.addEventListener("touchmove", (e) => {
    if (touchY === null || !canvas.classList.contains("column") || e.touches.length !== 1) return;
    const y = e.touches[0]!.clientY;
    const dy = y - touchY;
    touchY = y;
    if (scrollsItself(e.target as Element, -dy)) return;
    e.preventDefault();
    view.oy += dy;
    applyView();
  }, { passive: false });
  canvas.addEventListener("mousedown", (e) => {
    if ((e.target as Element).closest(".agent-frame")) return;
    if (e.button !== 0 && e.button !== 1) return;
    e.preventDefault();
    const sx = e.clientX;
    const sy = e.clientY;
    const ox0 = view.ox;
    const oy0 = view.oy;
    let engaged = e.button === 1;
    const move = (ev: MouseEvent): void => {
      const dx = ev.clientX - sx;
      const dy = ev.clientY - sy;
      if (!engaged && dx * dx + dy * dy > 16) {
        engaged = true;
        canvas.classList.add("panning");
      }
      if (engaged) {
        moving();
        view.ox = ox0 + dx;
        view.oy = oy0 + dy;
        applyView();
      }
    };
    const up = (): void => {
      canvas.classList.remove("panning");
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  });
  const screenToWorld = (clientX: number, clientY: number): { x: number; y: number } => worldAt(clientX, clientY, canvas.getBoundingClientRect(), view);

  // ─── THE PAGE SERVICES a renderer uses (`ctx.page`) ───────────────
  // the agents this page placed just now: their first start is due (a terminal)
  const placing = new Set<Promise<void>>();
  const placedNow = new Map<string, string[]>();
  const reconnects = new Set<() => void>();
  ws.onOpen(() => {
    // the socket came back: the state again, then whoever re-attaches
    void ws.call(CANVAS, { type: "state" }).then((r) => {
      try {
        take(stateOf(r, CANVAS));
        draw();
      } catch (e) {
        toast(`✕ ${(e as Error).message}`);
      }
    });
    for (const fn of [...reconnects]) fn();
  });
  const services: PageServices = {
    terminal: (ctx) =>
      mountTerminal(ctx, {
        choice: () => terminalChoice,
        onChoice: (fn) => {
          choiceEars.add(fn);
          return () => choiceEars.delete(fn);
        },
        ended: (id) => controls.hide(id),
        placed: async (id) => {
          await Promise.all([...placing]);
          const argv = placedNow.get(id);
          placedNow.delete(id);
          return { start: argv !== undefined, argv: argv ?? [] };
        },
        onReconnect: (fn) => {
          reconnects.add(fn);
          return () => reconnects.delete(fn);
        },
      }),
    // a GL cell: the renderer's part (its gl source, or a function) in the ONE shared scene
    gl: (ctx: RendererCtx, part: GlFn | string) => {
      let gone = false;
      const key = `part:${ctx.id}`;
      void ensureGlHost().then((h) => {
        if (!gone) h.installPart(key, part as GlPart | string, { agent_id: ctx.id, call: ctx.agent.call, on: ctx.agent.on, bus: ctx.bus });
      });
      return () => {
        gone = true;
        glHost?.removeView(key);
      };
    },
    files: (ctx, opts) => mountFiles(ctx, opts),
    preview: (ctx, opts) => mountPreview(ctx, opts),
    get skin(): string {
      return skinNow().skin.text;
    },
  };
  // ctx.fit keeps a frame where the canvas holds it and asks for the new w/h
  const placeOf = (id: string): { x: number; y: number } | null => {
    const p = cells.get(id)?.place;
    return p === undefined ? null : { x: p.x, y: p.y };
  };
  const renderers = new Renderers({ calls: ws, bus, canvas: CANVAS, services, placeOf, ...(o.open !== undefined ? { open: o.open } : {}) });

  // THE CANVAS'S PRESETS (its `presets` verb): the records a pick or a drop makes, the
  // sidebar's id, the coding agents' finder's id. Asked when needed; the page holds none
  // of its own.
  const presets = async (): Promise<Presets | null> => {
    const r = (await ws.call(CANVAS, { type: "presets" })) as Record<string, unknown> | null;
    if (r === null || typeof r !== "object" || typeof r["error"] === "string") return null;
    const rec = r["records"] as Record<string, unknown> | undefined;
    const obj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
    return {
      ...(obj(rec) && obj(rec["terminal"]) && obj(rec["file"]) ? { records: { terminal: rec["terminal"], file: rec["file"] } } : {}),
      ...(typeof r["sidebar"] === "string" ? { sidebar: r["sidebar"] } : {}),
      ...(typeof r["programs"] === "string" ? { programs: r["programs"] } : {}),
    };
  };
  // THE CODING AGENTS: found once, when the '+' first opens (the finder runs its one line
  // through the person's login shell), and kept for every later open. A refused or failed
  // run keeps nothing: the next open asks again.
  let coding: Presets["coding"] = undefined;
  let finding: Promise<Presets["coding"]> | null = null;
  const findCoding = (finder: string): Promise<Presets["coding"]> =>
    (finding ??= ws.run(finder, PROGRAMS_ARGV).then((r) => {
      const lines = r !== null && typeof r === "object" ? (r as Record<string, unknown>)["lines"] : undefined;
      if (!Array.isArray(lines)) {
        finding = null;
        return undefined;
      }
      coding = codingOf(lines);
      return coding;
    }));
  /** the sidebar's id, once the presets named it */
  let sidebar: string | null = null;
  // ─── the sidebar: the agent the presets name, its own renderer, when the page may draw it ───
  void (async (): Promise<void> => {
    const id = (await presets())?.sidebar;
    if (id === undefined) return;
    sidebar = id;
    const r = (await ws.call(CANVAS, { type: "renderer", id })) as Record<string, unknown> | null;
    if (r === null || typeof r !== "object" || typeof r["source"] !== "string") return;
    sideMounted = true;
    showSide();
    await renderers.mount(id, side, { name: id, hasRenderer: true });
  })().catch((e: unknown) => console.error("[canvas] the sidebar did not draw:", e));

  // ─── frames ──────────────────────────────────────────────────────
  const frames = new Map<string, Frame>();
  const boxOf = (el: HTMLElement): Box => ({ x: parseFloat(el.style.left), y: parseFloat(el.style.top), w: parseFloat(el.style.width), h: parseFloat(el.style.height) });
  const same = (a: Box, b: Box): boolean => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;
  const setBox = (el: HTMLElement, b: Box): void => {
    el.style.left = `${b.x}px`;
    el.style.top = `${b.y}px`;
    el.style.width = `${b.w}px`;
    el.style.height = `${b.h}px`;
  };
  // in the column a frame's box is drawn, not the cell's own: a resize keeps its x/y/w
  const placeBox = (id: string, b: Box): Box => {
    if (layoutShown !== "column") return b;
    const p = cells.get(id)?.place;
    return p === undefined ? b : { x: p.x, y: p.y, w: p.w, h: b.h };
  };

  const startDrag = (e: MouseEvent, id: string, el: HTMLElement): void => {
    e.preventDefault();
    if (el.classList.contains("pinned")) return; // held on the screen, not the world
    el.classList.add("dragging");
    document.body.classList.add("dragging-frame");
    const origin = boxOf(el);
    trackDrag(window, e.clientX, e.clientY, origin, view.z, null, (b) => setBox(el, b), (b) => {
      el.classList.remove("dragging");
      document.body.classList.remove("dragging-frame");
      // ONE move, when the drag ends — never per frame
      if (!same(b, origin)) controls.moved(id, b);
    });
  };
  const startResize = (e: MouseEvent, id: string, el: HTMLElement, corner: string): void => {
    e.preventDefault();
    e.stopPropagation();
    if (el.classList.contains("pinned")) return;
    el.classList.add("resizing");
    document.body.classList.add("dragging-frame");
    const origin = boxOf(el);
    trackDrag(window, e.clientX, e.clientY, origin, view.z, corner, (b) => setBox(el, b), (b) => {
      el.classList.remove("resizing");
      document.body.classList.remove("dragging-frame");
      if (!same(b, origin)) controls.moved(id, placeBox(id, b));
    });
  };
  // MOBILE REORDER (owner 2026-10-12): the grip drags a cell up or down the column;
  // dropped, it takes the slot its centre is in — the canvas's `order`
  const startReorder = (e: PointerEvent, id: string, el: HTMLElement, grip: HTMLElement): void => {
    e.preventDefault();
    e.stopPropagation();
    if (el.classList.contains("pinned")) return;
    grip.setPointerCapture(e.pointerId);
    el.classList.add("dragging");
    document.body.classList.add("dragging-frame");
    const sy = e.clientY;
    const oy = parseFloat(el.style.top);
    const move = (ev: PointerEvent): void => {
      el.style.top = `${oy + (ev.clientY - sy) / view.z}px`;
    };
    const up = (): void => {
      grip.removeEventListener("pointermove", move);
      grip.removeEventListener("pointerup", up);
      grip.removeEventListener("pointercancel", up);
      el.classList.remove("dragging");
      document.body.classList.remove("dragging-frame");
      const now = ordered(order, cells.keys());
      const next = reorder(now, drawnRects, id, parseFloat(el.style.top));
      if (next.join("\n") === now.join("\n")) {
        const me = drawnRects[id];
        if (me !== undefined) el.style.top = `${me.y}px`;
        return;
      }
      controls.order(next);
    };
    grip.addEventListener("pointermove", move);
    grip.addEventListener("pointerup", up);
    grip.addEventListener("pointercancel", up);
  };

  const titleOf = (c: Cell): string => (c.display_name !== "" ? c.display_name : c.id);
  // an agent the list selected that is no cell of this canvas: drawn for fit only (its renderer is the canvas's `renderer`, #904)
  const guestOf = (id: string): Cell => ({ id, display_name: "", handler_module: "", has_renderer: true, delete_lock: false, place: { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false, pin: false } });
  // THE AGENTS LIST SELECTS (bus topic `sidebar`, `select {id}`): fit shows it
  const selectFit = (id: string): void => {
    if (fitPicked === id) return;
    fitPicked = id;
    if (vs.shown(innerWidth) === "fit") draw();
  };
  // the list's `select` of THIS page, never another tab's, and never the canvas itself or an agent the page mounts
  bus.on(SIDEBAR_TOPIC, (m, from, remote) => {
    const id = fitSelect(m, from, remote, sidebar === null ? [CANVAS] : [CANVAS, sidebar]);
    if (id !== null) selectFit(id);
    // the list said `ready`: it is told the agent fit shows
    else if (!remote && from !== null && (m as { type?: unknown } | null)?.type === "ready") told = "", tellList(from);
  });
  // THE LIST HIGHLIGHTS WHAT FIT SHOWS when it was not clicked (at start, after a stale pick): the list's own `restore`
  const NOTHING = "\u0000";
  let told = "";
  let listId: string | null = null;
  const tellList = (to: string | null = listId): void => {
    if (to === null) return;
    listId = to;
    if (fitPicked !== null) return;
    // fit has nothing to show (a canvas with no cell): the list is told so, and selects its first agent
    if (fitFrame === null) {
      if (vs.shown(innerWidth) === "fit" && told !== NOTHING) bus.post(SIDEBAR_TOPIC, { type: "restore", to, state: { selected: "" } }), (told = NOTHING);
      return;
    }
    const id = fitFrame.dataset["id"] ?? "";
    if (id === "" || id === told) return;
    told = id;
    bus.post(SIDEBAR_TOPIC, { type: "restore", to, state: { selected: id } });
  };
  const drawHead = (el: HTMLElement, c: Cell): void => {
    const idEl = el.querySelector(".frame-head .id") as HTMLElement;
    const title = titleOf(c);
    idEl.textContent = title === c.id ? title : `${title} · `;
    if (title !== c.id) {
      const code = document.createElement("code");
      code.style.cssText = "opacity:0.6;font-size:10px";
      code.textContent = c.id;
      idEl.appendChild(code);
    }
    const lockEl = el.querySelector(":scope > .frame-head .lock") as HTMLElement;
    lockEl.classList.toggle("locked", c.delete_lock);
    lockEl.textContent = c.delete_lock ? "🔒" : "🔓";
    lockEl.title = c.delete_lock ? "unlock (allow delete)" : "lock (refuse delete)";
  };

  // THE FRAME, as it always was: its head (name, grip, pin, lock, reload, min, max,
  // close), its body (the renderer's shadow host) and a handle on each corner
  const makeShell = (cell: Cell, rect: Rect): Frame => {
    const el = document.createElement("div");
    el.className = "agent-frame";
    el.dataset.id = cell.id; // the cell's agent id, for anyone addressing the DOM
    el.dataset["agent"] = cell.id;
    el.dataset["part"] = "frame";
    // every cell is an agent of the host now
    el.dataset.side = "host";
    el.style.left = `${rect.x}px`;
    el.style.top = `${rect.y}px`;
    el.style.width = `${rect.width}px`;
    el.style.height = `${rect.height}px`;
    el.innerHTML = frameHtml(cell.delete_lock);
    drawHead(el, cell);
    world.appendChild(el);
    const id = cell.id;
    const head = el.querySelector(".frame-head") as HTMLElement;
    head.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return; // a right click opens the head's menu
      if ((e.target as Element).closest(".actions")) return;
      if (canvas.classList.contains("column")) return; // mobile: the grip reorders
      startDrag(e, id, el);
    });
    // MINIMIZE TO ITS BAR (owner 2026-10-12): a double click on the head; again: back
    head.addEventListener("dblclick", (e) => {
      if ((e.target as Element).closest(".actions, .grip")) return;
      e.stopPropagation();
      controls.min(id);
    });
    const on = (sel: string, fn: (e: MouseEvent) => void): void =>
      (el.querySelector(sel) as HTMLElement).addEventListener("click", (e) => {
        e.stopPropagation();
        fn(e);
      });
    on(".min", () => controls.min(id));
    on(".max", () => controls.max(id));
    on(".reload", () => void renderers.redraw(id)); // page-only: the renderer mounts again
    on(".pin", () => controls.pin(id, cells.get(id)?.place.pin !== true));
    on(".lock", () => controls.lock(id, cells.get(id)?.delete_lock !== true));
    // ✕ HIDES the frame; Shift+✕ deletes the agent (`cell_menu.ts`)
    on(".close", (e) => {
      if (closeIntent(e.shiftKey) === "delete") deleteCell(id);
      else controls.hide(id);
    });
    const grip = el.querySelector(":scope > .frame-head .grip") as HTMLElement;
    grip.addEventListener("pointerdown", (e) => startReorder(e, id, el, grip));
    for (const h of el.querySelectorAll<HTMLElement>(":scope > .resize-handle")) {
      h.addEventListener("mousedown", (e) => startResize(e, id, el, h.dataset.corner ?? "se"));
    }
    head.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openCellMenu(id, e.clientX, e.clientY);
    });
    const body = el.querySelector(".frame-body") as HTMLElement;
    // a guest (no cell here) is mounted under its own key: the page may hold that agent already (the sidebar)
    const key = cells.has(id) ? id : guestKey(id);
    const f: Frame = { el, body, cell, key };
    frames.set(id, f);
    void renderers.mount(id, body, { name: titleOf(cell), hasRenderer: cell.has_renderer }, key);
    return f;
  };
  const removeFrame = (id: string, gone = false): void => {
    const f = frames.get(id);
    if (f === undefined) return;
    renderers.unmount(f.key, gone);
    f.el.remove();
    frames.delete(id);
  };

  // DELETE a cell's agent (Shift+✕ and the head's menu): a locked one is said, not sent
  const deleteCell = (id: string): void => {
    if (cells.get(id)?.delete_lock === true) {
      toast(`✕ ${id} is locked — unlock it to delete`);
      return;
    }
    controls.delete(id);
    // a deleted guest: fit falls back to the first cell
    if (!cells.has(id) && pickedAfterDelete(fitPicked, id) === null && fitPicked !== null) {
      fitPicked = null;
      if (vs.shown(innerWidth) === "fit") draw();
    }
  };
  // THE HEAD'S MENU (right-click, #133): one at a time, closed by a pick, a click outside it or Esc
  let cellMenuEl: HTMLElement | null = null;
  const closeCellMenu = (): void => {
    cellMenuEl?.remove();
    cellMenuEl = null;
  };
  const openCellMenu = (id: string, x: number, y: number): void => {
    closeCellMenu();
    const menu = document.createElement("div");
    menu.className = "cell-menu";
    menu.dataset["part"] = "cell-menu";
    menu.setAttribute("role", "menu");
    for (const item of CELL_MENU) {
      const b = document.createElement("button");
      b.type = "button";
      b.setAttribute("role", "menuitem");
      b.dataset["intent"] = item.intent;
      b.dataset["part"] = `menu:${item.intent}`;
      b.textContent = item.label;
      b.title = item.title;
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        closeCellMenu();
        if (item.intent === "hide") controls.hide(id);
        else deleteCell(id);
      });
      menu.appendChild(b);
    }
    document.body.appendChild(menu);
    const box = menu.getBoundingClientRect();
    menu.style.left = `${Math.max(0, Math.min(x, innerWidth - box.width - 4))}px`;
    menu.style.top = `${Math.max(0, Math.min(y, innerHeight - box.height - 4))}px`;
    cellMenuEl = menu;
  };
  window.addEventListener("pointerdown", (e) => {
    if (cellMenuEl !== null && !cellMenuEl.contains(e.target as Node)) closeCellMenu();
  });

  // ─── DRAWING the state ───────────────────────────────────────────
  let layoutShown: Layout | null = null;
  let modeShown: ViewMode | null = null;
  let beforeCol: { z: number; ox: number; oy: number } | null = null; // the camera spatial held when col began
  let fitFrame: HTMLElement | null = null; // the frame fit fills the pane with
  // the pinned cell stays in the world, placed against the camera: full width, on the
  // screen's bottom, at screen scale, half the screen at most
  function placePinned(): void {
    const f = pinnedId !== null ? frames.get(pinnedId) : undefined;
    if (f === undefined) return;
    const box = canvas.getBoundingClientRect();
    const h = Math.min(drawnRects[f.cell.id]?.height ?? 320, box.height * 0.5);
    f.el.style.transformOrigin = "0 0";
    f.el.style.transform = `scale(${1 / view.z})`;
    f.el.style.left = `${(8 - view.ox) / view.z}px`;
    f.el.style.top = `${(box.height - h - 8 - view.oy) / view.z}px`;
    f.el.style.width = `${box.width - 16}px`;
    f.el.style.height = `${h}px`;
  }
  const applyRect = (el: HTMLElement, r: Rect | undefined): void => {
    if (r === undefined) return;
    el.style.left = `${r.x}px`;
    el.style.top = `${r.y}px`;
    el.style.width = `${r.width}px`;
    el.style.height = `${r.height}px`;
  };
  let bgShown = "";
  const drawBg = (): void => {
    // ONLY UNDER A WEB SKIN: a native backdrop shows the window's own material
    const web = skinNow().skin.backdrop === "web";
    bg.dataset["background"] = web ? "drawn" : "none";
    const source = web ? bgSourceOf(bgState) : "";
    if (source === bgShown) return;
    bgShown = source;
    if (source === "") {
      glHost?.removeView(BG_PART);
      return;
    }
    void ensureGlHost().then((h) => {
      if (bgShown !== source) return;
      h.installPart(BG_PART, source, { agent_id: BG_PART });
    });
  };
  function draw(): void {
    const ids = ordered(order, cells.keys());
    const shown = ids.filter((id) => cells.get(id)!.place.hidden !== true);
    const mode = vs.shown(innerWidth);
    // FIT (#905): the agent the list selected (else the first) fills the pane. It is the full view below
    // (one member, the page's camera off), sized to the pane; an agent that is no cell here is drawn as a guest.
    const fitId = mode === "fit" ? fitTarget(fitPicked, shown) : null;
    const known = new Map(cells);
    if (fitId !== null && !known.has(fitId)) known.set(fitId, guestOf(fitId));
    // VIEWED FULL (owner 2026-10-11): one cell fills the page; Esc brings the canvas back
    const fullId = fitId ?? (mode === "fit" ? null : (shown.find((id) => cells.get(id)!.place.max) ?? null));
    const members = fullId !== null ? [fullId] : shown;
    const layout: Layout = mode === "col" ? "column" : "free";
    const column = layout === "column" && fullId === null;
    const free: Record<string, Rect> = {};
    for (const id of ids) {
      const p = cells.get(id)!.place;
      free[id] = { x: p.x, y: p.y, width: p.w, height: p.h };
    }
    if (fitId !== null) free[fitId] = fitRect(canvas.clientWidth, canvas.clientHeight);
    const mins = new Set(shown.filter((id) => cells.get(id)!.place.min));
    let rects = free;
    if (column) {
      rects = stack(shown, free, mins);
      columnBottom = Object.entries(rects).reduce((m, [id, r]) => Math.max(m, r.y + (mins.has(id) ? 0 : r.height)), 0);
    }
    drawnRects = rects;
    modeShown = mode;
    if (layout !== layoutShown) {
      // col takes the camera for its own; leaving it gives spatial back what it held before
      if (layout === "column") beforeCol = { ...view };
      else if (layoutShown === "column") {
        Object.assign(view, cameraAfterCol(beforeCol));
        targetZ = view.z;
        beforeCol = null;
      }
      layoutShown = layout;
      if (layout === "column") view.oy = 0;
    }
    for (const id of members) {
      const c = known.get(id)!;
      const f = frames.get(id);
      if (f === undefined) {
        makeShell(c, rects[id]!);
        continue;
      }
      const was = f.cell;
      f.cell = c;
      if (!f.el.classList.contains("pinned")) applyRect(f.el, rects[id]);
      drawHead(f.el, c);
      // a renderer that came or went, or the name a name-only frame shows: drawn again
      if (f.key !== (cells.has(id) ? id : guestKey(id)) || was.has_renderer !== c.has_renderer || (!c.has_renderer && titleOf(was) !== titleOf(c))) {
        removeFrame(id);
        makeShell(c, rects[id]!);
      }
    }
    for (const id of [...frames.keys()]) if (!members.includes(id)) removeFrame(id, true);
    // DOM order follows the canvas's order (later on top) — moved only when it differs:
    // a moved node reloads what it holds (a renderer's <iframe>)
    const want = members.map((id) => frames.get(id)?.el).filter((el): el is HTMLElement => el !== undefined);
    const have = [...world.children].filter((el) => el.classList.contains("agent-frame"));
    if (want.some((el, i) => have[i] !== el)) for (const el of want) world.appendChild(el);
    canvas.classList.toggle("column", column);
    pinnedId = column ? (shown.find((id) => cells.get(id)!.place.pin) ?? null) : null;
    for (const [id, f] of frames) {
      const on = id === pinnedId;
      if (!on && f.el.classList.contains("pinned")) {
        f.el.classList.remove("pinned");
        f.el.style.transform = "";
        applyRect(f.el, rects[id]);
      }
      f.el.classList.toggle("pinned", on);
      f.el.querySelector(":scope > .frame-head .pin")?.classList.toggle("on", f.cell.place.pin);
      f.el.classList.toggle("minimized", fullId === null && mins.has(id));
      f.el.classList.toggle("full", id === fullId && fitId === null);
      const max = f.el.querySelector(":scope > .frame-head .max");
      if (max) max.textContent = id === fullId ? "⤡" : "⤢";
    }
    canvas.classList.toggle("full-view", fullId !== null && fitId === null);
    canvas.classList.toggle("fit", fitId !== null);
    fitFrame = fitId !== null ? (frames.get(fitId)?.el ?? null) : null;
    tellList();
    // the address names the cell viewed full (`#<id>`), and nothing once it is back (fit keeps none)
    const hash = fullId === null || fitId !== null ? "" : `#${encodeURIComponent(fullId)}`;
    if (typeof history !== "undefined" && location.hash !== hash) history.replaceState(null, "", `${location.pathname}${location.search}${hash}`);
    fullHint.hidden = fullId === null || fitId !== null;
    if (fullId !== null && fitId === null) fullName.textContent = titleOf(cells.get(fullId)!);
    applyView();
    drawBg();
    renderFileTrees();
  }

  // ─── THE CANVAS'S EVENTS ─────────────────────────────────────────
  ws.onCanvas((p) => {
    switch (p["type"]) {
      case "frame": {
        const c = cellOf(p["cell"]);
        if (c === null) return;
        cells.set(c.id, c);
        if (!order.includes(c.id)) order = [...order, c.id];
        return draw();
      }
      case "redraw": {
        if (typeof p["id"] !== "string") return;
        // a renderer that came after its frame was drawn (an agent writing its view late):
        // the frame is made again, now with it
        const c = cells.get(p["id"]);
        if (c !== undefined && !c.has_renderer) {
          cells.set(c.id, { ...c, has_renderer: true });
          return draw();
        }
        void renderers.redraw(p["id"]);
        return;
      }
      case "drop":
        if (typeof p["id"] !== "string") return;
        cells.delete(p["id"]);
        if (fitPicked === p["id"]) fitPicked = null;
        order = order.filter((x) => x !== p["id"]);
        return draw();
      case "canvas":
        if (Array.isArray(p["order"])) order = p["order"].filter((x): x is string => typeof x === "string");
        if (p["bg"] !== undefined && p["bg"] !== null && typeof p["bg"] === "object") {
          const s = (p["bg"] as Record<string, unknown>)["source"];
          bgState = { source: typeof s === "string" ? s : null };
        }
        if (typeof p["skin"] === "string" || p["skin"] === null) setSkin(p["skin"] as string | null);
        if (typeof p["terminal_renderer"] === "string") setChoice(p["terminal_renderer"]);
        return draw();
    }
  });

  // ─── CAMERA moves the tree asks for ──────────────────────────────
  const moveTo = (id: string): void => {
    if (vs.shown(innerWidth) === "fit") return selectFit(id); // fit: the agent fills the pane
    const c = cells.get(id);
    if (c === undefined) return;
    if (c.place.hidden) controls.show(id);
    const r = drawnRects[id] ?? { x: c.place.x, y: c.place.y, width: c.place.w, height: c.place.h };
    const rect = canvas.getBoundingClientRect();
    view.ox = rect.width / 2 - (r.x + r.width / 2) * view.z;
    view.oy = rect.height / 2 - (r.y + r.height / 2) * view.z;
    applyView();
    const f = frames.get(id);
    if (f === undefined) return;
    f.el.classList.add("flash");
    setTimeout(() => f.el.classList.remove("flash"), 900);
  };
  // THE FILE TREE and THE PREVIEWER (page services) read the canvas through this
  const asRec = (c: Cell): Record<string, unknown> => ({ id: c.id, parent_id: CANVAS, handler_module: c.handler_module, display_name: c.display_name });
  setFilesDeps({
    hostAgents: async () => [...cells.values()].map(asRec),
    hostRecords: () => [...cells.values()].map(asRec),
    // a tree cell reads ITS CANVAS through its `$parent`: the full tree below it
    reflectParent: () => ws.reflect(CANVAS, { tree: "all", detail: "full" }),
    cellsFor: (id) => (cells.has(id) ? [id] : []),
    isHidden: (id) => cells.get(id)?.place.hidden === true,
    moveTo,
    view: (id, focus) => {
      if (focus || vs.shown(innerWidth) === "fit") return moveTo(id);
      const c = cells.get(id);
      if (c === undefined) return;
      if (c.place.hidden) controls.show(id);
      if (!c.place.max) controls.max(id);
    },
    viewed: () => fitFrame?.dataset["id"] ?? [...cells.values()].find((c) => c.place.max && !c.place.hidden)?.id ?? CANVAS,
    mac: onMac(),
    open: (id) => toast(`${id} is not on this canvas`),
    fresh: () => false,
    freshIds: () => [],
    deleteAgent: (id) => deleteCell(id),
    mountAgentView: async (id, el) => {
      const off = renderers.embed(id, el);
      return { unmount: off };
    },
  });

  // ─── MAKING AGENTS ON THIS CANVAS (the popup, a drop) ────────────
  // every make carries its `meta`: the canvas places the frame there
  const placeAt = (w: { x: number; y: number }, size: { w: number; h: number }): Box => ({ x: Math.round(w.x), y: Math.round(w.y), w: size.w, h: size.h });
  const make = (payload: Record<string, unknown>, argv: string[] | null): void => {
    const p = ask(payload).then((r) => {
      const id = r?.["id"];
      if (typeof id === "string" && argv !== null) placedNow.set(id, argv);
    });
    placing.add(p);
    void p.finally(() => placing.delete(p));
  };
  // the records a pick makes come from the presets the popup was opened with
  const onPick = (p: Pick, w: { x: number; y: number }, records: Presets["records"]): void => {
    const need = (): NonNullable<Presets["records"]> | null => {
      if (records === undefined) toast("✕ the canvas gave no presets: nothing to make");
      return records ?? null;
    };
    if (p.kind === "terminal") {
      const r = need();
      if (r !== null) make({ type: "create", record: { ...r.terminal }, meta: placeAt(w, { w: 480, h: 320 }) }, []);
    }
    // a CODING AGENT: the human's own program, started in a terminal (its exec agent runs EXACTLY that line)
    else if (p.kind === "coding") {
      const r = need();
      if (r !== null) make({ type: "create", record: { ...r.terminal, display_name: p.name, allowed: [exactLine([p.path])] }, meta: placeAt(w, { w: 760, h: 480 }) }, [p.path]);
    } else if (p.kind === "files") {
      const r = need();
      if (r !== null) make({ type: "create", record: { ...fileRecord(r.file, "dir", ""), display_name: "file tree" }, meta: placeAt(w, { w: 360, h: 560 }) }, null);
    }
    else if (p.kind === "bundle") make({ type: "spawn", bundle: p.starter, meta: placeAt(w, { w: 480, h: 360 }) }, null);
    else if (p.kind === "mcp") {
      const url = prompt("The MCP server's endpoint")?.trim();
      if (url === undefined || url === "") return;
      const key = prompt("A static API key (empty: none)")?.trim();
      make({ type: "add_mcp", url, ...(key ? { key } : {}) }, null);
    }
  };
  // THE ACTION POPUP: a double click on empty canvas, or ⌘K / Ctrl-K at the pointer
  let pointer: { x: number; y: number } | null = null;
  const pointerAt = (): { x: number; y: number } => pointer ?? boxCentre(canvas.getBoundingClientRect());
  canvas.addEventListener("mousemove", (e) => {
    pointer = { x: e.clientX, y: e.clientY };
  });
  const openPopup = async (sx: number, sy: number): Promise<void> => {
    let w = screenToWorld(sx, sy);
    const got = await presets();
    openActionPopup({
      screenX: sx,
      screenY: sy,
      presets: withCoding(got, coding),
      // the first open: the coding tiles fill in when the finder answers
      ...(coding === undefined && got?.programs !== undefined ? { programs: findCoding(got.programs) } : {}),
      title: "add to the canvas",
      onMove: (nx: number, ny: number): void => {
        w = screenToWorld(nx, ny);
      },
      onPick: (p: Pick): void => onPick(p, w, got?.records),
    });
  };
  canvas.addEventListener("dblclick", (e) => {
    if ((e.target as Element).closest(".agent-frame")) return;
    void openPopup(e.clientX, e.clientY);
  });

  // THE DROP (#134, #135): tree rows dragged onto the canvas land where they are
  // dropped — an agent of this canvas moved there (shown when hidden), a file or a
  // folder made as its file agent
  canvas.addEventListener("dragover", (e) => {
    if (!e.dataTransfer?.types.includes(DRAG_MIME)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    canvas.classList.add("drop-target");
  });
  canvas.addEventListener("dragleave", (e) => {
    if (!canvas.contains(e.relatedTarget as Node | null)) canvas.classList.remove("drop-target");
  });
  canvas.addEventListener("drop", (e) => {
    canvas.classList.remove("drop-target");
    if (!e.dataTransfer?.types.includes(DRAG_MIME)) return;
    e.preventDefault();
    const got = decodeDrag(e.dataTransfer.getData(DRAG_MIME));
    if ("error" in got) return toast(`✕ ${got.error}`);
    // several items sit around the drop point, one slot each (no two overlap)
    const plan = dropPlan(got.items, e.clientX, e.clientY, canvas.getBoundingClientRect(), view, DROP_SLOT);
    void (async (): Promise<void> => {
      const records = (await presets())?.records;
      for (const { item: it, x, y } of plan) {
        if (it.kind === "agent") {
          const c = cells.get(it.id);
          if (c === undefined) {
            toast(`${it.id} is not on this canvas`);
            continue;
          }
          if (c.place.hidden) controls.show(it.id);
          controls.moved(it.id, { x, y, w: c.place.w, h: c.place.h });
          continue;
        }
        if (records === undefined) {
          toast("✕ the canvas gave no presets: nothing to make");
          return;
        }
        make({ type: "create", record: fileRecord(records.file, it.kind, it.path), meta: { x: Math.round(x), y: Math.round(y), w: DROP_SLOT.width, h: DROP_SLOT.height } }, null);
      }
    })();
  });

  // ESC LEAVES FULL VIEW, unless the keyboard is in an editor (a terminal, a text field)
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && cellMenuEl !== null) {
      closeCellMenu();
      return;
    }
    const full = [...cells.values()].find((c) => c.place.max && !c.place.hidden);
    if (e.key !== "Escape" || full === undefined || vs.shown(innerWidth) === "fit" || document.querySelector(".action-popup")) return;
    const t = (document.activeElement as HTMLElement | null)?.shadowRoot?.activeElement ?? document.activeElement;
    const el = t as HTMLElement | null;
    if (el && (el.isContentEditable || el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.closest(".xterm"))) return;
    e.preventDefault();
    controls.max(full.id);
  });
  window.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      void openPopup(pointerAt().x, pointerAt().y);
    }
  });

  take(o.state);
  applyView();
  draw();
}
