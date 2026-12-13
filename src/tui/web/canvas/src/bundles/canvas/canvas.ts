import { CANVAS_CSS } from "./styles.ts";
import { PROGRAMS_ARGV, codingOf, openActionPopup, withCoding } from "./action_popup.ts";
import type { Pick, Presets } from "./action_popup.ts";
import { onMac } from "./viewer.ts";
import { createGlHost } from "./gl_host.ts";
import type { GlHost, GlPart } from "./gl_host.ts";
import { layoutFor } from "./layout.ts";
import type { Layout, Rect } from "./layout.ts";
import { CELL_MENU, closeIntent } from "./cell_menu.ts";
import { frameControls, trackDrag } from "./frame_controls.ts";
import { SIDEBAR_TOPIC, VIEW_MODES, fitRect, fitSelect, viewSwitch } from "./view_mode.ts";
import type { ViewMode } from "./view_mode.ts";
import type { Box } from "./frame_controls.ts";
import {
  DROP_SLOT,
  EMPTY,
  bgOf,
  centreOn,
  columnCamera,
  deleted,
  landSteps,
  escapes,
  fitPicked,
  headOf,
  heard,
  keptBox,
  layoutCamera,
  listTold,
  makeOf,
  mcpMake,
  menuAt,
  modelOf,
  moveToOf,
  pinnedBox,
  planOf,
  presetsOf,
  pressedOf,
  refitOf,
  remade,
  reordered,
  sideHidden,
  stateOf,
  switchOf,
  titleOf,
  viewOf,
  viewedOf,
  wheelZoom,
  zoomStep,
} from "./canvas_state.ts";
import type { CanvasState, Cell, Model, Reveal } from "./canvas_state.ts";
import { createDocking } from "./dock_page.js";
import { DRAG_MIME, boxCentre, decodeDrag, dropPlan, openedItems, worldAt, zoomAbout } from "../files/drag.ts";
import type { DragItem } from "../files/drag.ts";
import { filesShown, renderFileTrees, setFilesDeps } from "../files/files_deps.ts";
import { mountFiles } from "../files/files_view.ts";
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
// What the page decides is `canvas_state.ts` (pure); this file reads the page and binds the DOM to it.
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

/** A frame's inner markup: its head (name, grip, pin, lock, reload, min, max, close; `drawHead` fills the lock),
 * its body (the renderer's shadow host) and a handle on each corner. */
export const frameHtml = (): string => `
      <div class="frame-head" data-part="frame-head">
        <span class="id" data-part="frame-title"></span>
        <span class="grip" data-part="grip" title="drag to reorder">⠿</span>
        <span class="actions">
          <span class="pin" data-part="pin" title="pin to the screen's bottom (mobile)">📌</span>
          <span class="lock" data-part="lock"></span>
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
  unreg: () => void; // the frame is no more a target of a dock drag
}

export async function mountCanvas(o: CanvasOptions): Promise<void> {
  const { ws, bus, mount } = o;
  const CANVAS = o.canvas;

  // ─── the canvas's state, as its events keep it (`canvas_state.ts` `heard`) ───
  let m: Model = EMPTY;
  const choiceEars = new Set<() => void>();
  // the next model: a skin or a terminal choice that changed is applied
  const adopt = (next: Model): void => {
    const was = m;
    m = next;
    if (next.skin !== was.skin && next.skin !== null) installNamed(next.skin);
    if (next.terminal !== was.terminal) for (const fn of [...choiceEars]) fn();
  };
  const take = (s: CanvasState): void => {
    adopt(modelOf(s, m.picked, m.docked));
    document.title = s.display_name;
  };
  function installNamed(name: string): void {
    const stock = stockSkin(name);
    if (stock === undefined) return console.error(`[canvas] no stock skin ${name}`);
    const c = compileSkin(stock.tokens);
    if (!c.ok) return console.error(`[canvas] the skin ${name} does not compile: ${c.error}`);
    installSkin(name, c.skin);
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
    const sw = switchOf(vs.mode(), innerWidth);
    for (const [mode, b] of switchBtns) b.setAttribute("aria-pressed", String(sw.pressed[mode]));
    switchEl.hidden = sw.hidden;
    canvas.dataset["view"] = sw.view;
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
  let glHost: GlHost | null = null;
  let glMaking: Promise<GlHost> | null = null;
  let columnBottom = 0; // the column's last cell's bottom, view coordinates
  let pinnedId: string | null = null; // mobile: the cell held on the screen
  let drawnRects: Record<string, Rect> = {};
  const pane = (): { width: number; height: number } => ({ width: canvas.clientWidth, height: canvas.clientHeight });
  const lockMobile = (): void => {
    if (!canvas.classList.contains("column")) return;
    const pinnedHeight = pinnedId !== null ? (drawnRects[pinnedId]?.height ?? 320) : null;
    Object.assign(view, columnCamera(pane(), view.oy, layoutFor(innerWidth) !== "column", pinnedHeight, columnBottom));
    targetZ = view.z;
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
    side.hidden = sideHidden(sideMounted, innerWidth);
  };
  const refit = (): void => {
    showSide();
    paintSwitch();
    glHost?.resize();
    applyView();
    // crossing 768px switches between the column and the free canvas; fit: the agent takes the pane's new size
    const r = refitOf(modeShown, vs.shown(innerWidth), fitFrame !== null);
    if (r === "draw") draw();
    else if (r === "fit" && fitFrame !== null) applyRect(fitFrame, fitRect(canvas.clientWidth, canvas.clientHeight));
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
      Object.assign(view, zoomAbout(view, { x: box.width / 2, y: box.height / 2 }, zoomStep(view.z, targetZ)));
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
      // BACK TO 1 EXACTLY (owner 2026-10-13, the flicker): `wheelZoom` snaps to 1
      targetZ = wheelZoom(targetZ, e.deltaY);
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
        choice: () => m.terminal,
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
    // a view group's own view (#1099): its layout, drawn as a dock
    dock: (ctx) => dock.service(ctx),
    files: (ctx, opts) => mountFiles(ctx, opts),
    preview: (ctx, opts) => mountPreview(ctx, opts),
    get skin(): string {
      return skinNow().skin.text;
    },
  };
  // ctx.fit keeps a frame where the canvas holds it and asks for the new w/h
  const placeOf = (id: string): { x: number; y: number } | null => {
    const p = m.cells.get(id)?.place;
    return p === undefined ? null : { x: p.x, y: p.y };
  };
  const renderers = new Renderers({ calls: ws, bus, canvas: CANVAS, services, placeOf, ...(o.open !== undefined ? { open: o.open } : {}) });

  // THE CANVAS'S PRESETS (its `presets` verb): the records a pick or a drop makes, the
  // sidebar's id, the coding agents' finder's id. Asked when needed; the page holds none
  // of its own.
  const presets = async (): Promise<Presets | null> => presetsOf(await ws.call(CANVAS, { type: "presets" }));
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

  const startDrag = (e: MouseEvent, id: string, el: HTMLElement): void => {
    e.preventDefault();
    if (el.classList.contains("pinned")) return; // held on the screen, not the world
    el.classList.add("dragging");
    document.body.classList.add("dragging-frame");
    const origin = boxOf(el);
    // over another cell the zone shows (#1099); a drop there docks it, and the cell does not move
    const move = dock.dragCell(id, (b: Box) => controls.moved(id, b));
    trackDrag(window, e.clientX, e.clientY, origin, view.z, null, (b) => setBox(el, b), (b) => {
      el.classList.remove("dragging");
      document.body.classList.remove("dragging-frame");
      // ONE move, when the drag ends — never per frame
      if (!same(b, origin)) move(b);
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
      // in the column a frame's box is drawn, not the cell's own: a resize keeps its x/y/w
      if (!same(b, origin)) controls.moved(id, keptBox(layoutShown, m.cells.get(id)?.place, b));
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
      const next = reordered(m, drawnRects, id, parseFloat(el.style.top));
      if (next === null) {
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

  // THE AGENTS LIST SELECTS (bus topic `sidebar`, `select {id}`): fit shows it
  const selectFit = (id: string): void => {
    const r = fitPicked(m, id, vs.shown(innerWidth));
    m = r.model;
    if (r.draw) draw();
  };
  // the list's `select` of THIS page, never another tab's, and never the canvas itself or an agent the page mounts
  bus.on(SIDEBAR_TOPIC, (msg, from, remote) => {
    // the list's open button (or its drag out of the panel): the file or folder lands as a
    // tree drop at the canvas's centre (nothing lands for any other message)
    const r = canvas.getBoundingClientRect();
    land(openedItems(msg, remote), r.left + r.width / 2, r.top + r.height / 2);
    const id = fitSelect(msg, from, remote, sidebar === null ? [CANVAS] : [CANVAS, sidebar]);
    if (id !== null) selectFit(id);
    // the list said `ready`: it is told the agent fit shows
    else if (!remote && from !== null && (msg as { type?: unknown } | null)?.type === "ready") told = "", tellList(from), dock.tell();
  });
  // THE LIST HIGHLIGHTS WHAT FIT SHOWS when it was not clicked (at start, after a stale pick): the list's own `restore`
  let told = "";
  let listId: string | null = null;
  const tellList = (to: string | null = listId): void => {
    if (to === null) return;
    listId = to;
    const r = listTold(m, fitFrame === null ? null : (fitFrame.dataset["id"] ?? ""), vs.shown(innerWidth) === "fit", told);
    told = r.told;
    if (r.selected !== null) bus.post(SIDEBAR_TOPIC, { type: "restore", to, state: { selected: r.selected } });
  };
  const drawHead = (el: HTMLElement, c: Cell): void => {
    const h = headOf(c);
    const idEl = el.querySelector(".frame-head .id") as HTMLElement;
    idEl.textContent = h.name;
    if (h.id !== null) {
      const code = document.createElement("code");
      code.style.cssText = "opacity:0.6;font-size:10px";
      code.textContent = h.id;
      idEl.appendChild(code);
    }
    const lockEl = el.querySelector(":scope > .frame-head .lock") as HTMLElement;
    lockEl.classList.toggle("locked", h.locked);
    lockEl.textContent = h.lock;
    lockEl.title = h.lockTitle;
  };

  // THE FRAME, as it always was: its head (name, grip, pin, lock, reload, min, max,
  // close), its body (the renderer's shadow host) and a handle on each corner
  const makeShell = (cell: Cell, key: string, rect: Rect): Frame => {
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
    el.innerHTML = frameHtml();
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
    on(".pin", () => controls.pin(id, m.cells.get(id)?.place.pin !== true));
    on(".lock", () => controls.lock(id, m.cells.get(id)?.delete_lock !== true));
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
    const f: Frame = { el, body, cell, key, unreg: dock.register(cell, el) };
    frames.set(id, f);
    void renderers.mount(id, body, { name: titleOf(cell), hasRenderer: cell.has_renderer }, key);
    return f;
  };
  const removeFrame = (id: string, gone = false): void => {
    const f = frames.get(id);
    if (f === undefined) return;
    renderers.unmount(f.key, gone);
    f.unreg();
    f.el.remove();
    frames.delete(id);
  };

  // DELETE a cell's agent (Shift+✕ and the head's menu): a locked one is said, not sent
  const deleteCell = (id: string): void => {
    const r = deleted(m, id, vs.shown(innerWidth));
    if ("refuse" in r) return toast(r.refuse);
    controls.delete(id);
    // a deleted guest: fit falls back to the first cell
    m = r.model;
    if (r.draw) draw();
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
    const at = menuAt(x, y, menu.getBoundingClientRect(), { width: innerWidth, height: innerHeight });
    menu.style.left = `${at.left}px`;
    menu.style.top = `${at.top}px`;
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
    const b = pinnedBox(drawnRects[f.cell.id]?.height, canvas.getBoundingClientRect(), view);
    f.el.style.transformOrigin = "0 0";
    f.el.style.transform = `scale(${b.scale})`;
    f.el.style.left = `${b.left}px`;
    f.el.style.top = `${b.top}px`;
    f.el.style.width = `${b.width}px`;
    f.el.style.height = `${b.height}px`;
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
    const { background, source } = bgOf(skinNow().skin.backdrop === "web", m.bg);
    bg.dataset["background"] = background;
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
    // the view groups' cells: their members are drawn by them (#1099)
    m = { ...m, docked: dock.track(m.cells) };
    const plan = planOf(m, vs.shown(innerWidth), pane());
    dock.columns(plan.dock);
    columnBottom = plan.columnBottom;
    drawnRects = plan.rects;
    modeShown = plan.mode;
    // col takes the camera for its own; leaving it gives spatial back what it held before
    const cam = layoutCamera(layoutShown, plan.layout, { ...view }, beforeCol);
    Object.assign(view, cam.view);
    beforeCol = cam.before;
    if (cam.zoom !== null) targetZ = cam.zoom;
    layoutShown = plan.layout;
    const members = plan.frames.map((v) => v.id);
    for (const v of plan.frames) {
      const f = frames.get(v.id);
      if (f === undefined) {
        makeShell(v.cell, v.key, v.rect!);
        continue;
      }
      const was = f.cell;
      f.cell = v.cell;
      if (!f.el.classList.contains("pinned")) applyRect(f.el, v.rect);
      drawHead(f.el, v.cell);
      if (remade(was, f.key, v.cell, v.key)) {
        removeFrame(v.id);
        makeShell(v.cell, v.key, v.rect!);
      }
    }
    for (const id of [...frames.keys()]) if (!members.includes(id)) removeFrame(id, true);
    // DOM order follows the canvas's order (later on top) — moved only when it differs:
    // a moved node reloads what it holds (a renderer's <iframe>)
    const want = members.map((id) => frames.get(id)?.el).filter((el): el is HTMLElement => el !== undefined);
    const have = [...world.children].filter((el) => el.classList.contains("agent-frame"));
    if (want.some((el, i) => have[i] !== el)) for (const el of want) world.appendChild(el);
    canvas.classList.toggle("column", plan.column);
    pinnedId = plan.pinnedId;
    for (const v of plan.frames) {
      const f = frames.get(v.id)!;
      if (!v.pinned && f.el.classList.contains("pinned")) {
        f.el.classList.remove("pinned");
        f.el.style.transform = "";
        applyRect(f.el, v.rect);
      }
      f.el.classList.toggle("pinned", v.pinned);
      f.el.querySelector(":scope > .frame-head .pin")?.classList.toggle("on", v.pinOn);
      f.el.classList.toggle("minimized", v.minimized);
      f.el.classList.toggle("full", v.full);
      for (const [part, on] of pressedOf(v)) f.el.querySelector(`:scope > .frame-head [data-part="${part}"]`)?.setAttribute("aria-pressed", String(on));
      const max = f.el.querySelector(":scope > .frame-head .max");
      if (max) max.textContent = v.max;
    }
    canvas.classList.toggle("full-view", plan.fullView);
    canvas.classList.toggle("fit", plan.fit);
    fitFrame = plan.fitId !== null ? (frames.get(plan.fitId)?.el ?? null) : null;
    tellList();
    // the address names the cell viewed full (`#<id>`), and nothing once it is back (fit keeps none)
    if (typeof history !== "undefined" && location.hash !== plan.hash) history.replaceState(null, "", `${location.pathname}${location.search}${plan.hash}`);
    fullHint.hidden = plan.hint === null;
    if (plan.hint !== null) fullName.textContent = plan.hint;
    applyView();
    drawBg();
    renderFileTrees();
  }

  // ─── THE CANVAS'S EVENTS ─────────────────────────────────────────
  ws.onCanvas((p) => {
    const r = heard(m, p);
    adopt(r.model);
    if (r.draw) draw();
    if (r.remount !== null) void renderers.redraw(r.remount);
  });

  // ─── CAMERA moves the tree asks for ──────────────────────────────
  // fit: the agent fills the pane; else the camera centres it, or it is viewed full
  const reveal = (r: Reveal): void => {
    if (r.kind === "none") return;
    if (r.kind === "pick") return selectFit(r.id);
    if (r.show) controls.show(r.id);
    if (r.kind === "full") {
      if (r.max) controls.max(r.id);
      return;
    }
    Object.assign(view, centreOn(r.rect, canvas.getBoundingClientRect(), view.z));
    applyView();
    const f = frames.get(r.id);
    if (f === undefined) return;
    f.el.classList.add("flash");
    setTimeout(() => f.el.classList.remove("flash"), 900);
  };
  const moveTo = (id: string): void => reveal(moveToOf(m, vs.shown(innerWidth), id, drawnRects));
  // THE FILE TREE and THE PREVIEWER (page services) read the canvas through this
  const asRec = (c: Cell): Record<string, unknown> => ({ id: c.id, parent_id: CANVAS, handler_module: c.handler_module, display_name: c.display_name });
  setFilesDeps({
    hostAgents: async () => [...m.cells.values()].map(asRec),
    hostRecords: () => [...m.cells.values()].map(asRec),
    // a tree cell reads ITS CANVAS through its `$parent`: the full tree below it
    reflectParent: () => ws.reflect(CANVAS, { tree: "all", detail: "full" }),
    cellsFor: (id) => (m.cells.has(id) ? [id] : []),
    isHidden: (id) => m.cells.get(id)?.place.hidden === true,
    moveTo,
    view: (id, focus) => reveal(viewOf(m, vs.shown(innerWidth), id, focus, drawnRects)),
    viewed: () => viewedOf(m, fitFrame?.dataset["id"] ?? null, CANVAS),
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
    const r = makeOf(p, w, records);
    if ("refuse" in r) return toast(r.refuse);
    if ("payload" in r) return make(r.payload, r.argv);
    const url = prompt("The MCP server's endpoint");
    if (mcpMake(url, null) === null) return;
    const mcp = mcpMake(url, prompt("A static API key (empty: none)"));
    if (mcp !== null) make(mcp, null);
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

  // items landing at a screen point: several sit around it, one slot each (no two overlap)
  const land = (items: readonly DragItem[], x: number, y: number): void => {
    const plan = dropPlan(items, x, y, canvas.getBoundingClientRect(), view, DROP_SLOT);
    void (async (): Promise<void> => {
      for (const step of await landSteps(m, plan, presets)) {
        if (step.kind === "say" || step.kind === "stop") toast(step.text);
        else if (step.kind === "make") make(step.payload, null);
        else {
          if (step.show) controls.show(step.id);
          controls.moved(step.id, step.box);
        }
      }
    })();
  };

  // VIEW GROUPS (#1099): the docks' layouts, the drops on a cell and the column view as a dock (`dock_page.js`)
  const dock = createDocking({
    ws,
    canvas: CANVAS,
    store,
    el: canvas,
    cells: () => m.cells,
    ask,
    toast,
    embed: (id: string, el: HTMLElement) => renderers.embed(id, el),
    land,
    redraw: draw,
    tell: (marks: unknown) => bus.post(SIDEBAR_TOPIC, { type: "groups", marks }),
  });

  // THE DROP (#134, #135): tree rows dragged onto the canvas land where they are
  // dropped — an agent of this canvas moved there (shown when hidden), a file or a
  // folder made as its file agent
  canvas.addEventListener("dragover", (e) => {
    if (!e.dataTransfer?.types.includes(DRAG_MIME)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    canvas.classList.add("drop-target");
    dock.over(e.clientX, e.clientY);
  });
  canvas.addEventListener("dragleave", (e) => {
    if (canvas.contains(e.relatedTarget as Node | null)) return;
    canvas.classList.remove("drop-target");
    dock.end();
  });
  canvas.addEventListener("drop", (e) => {
    canvas.classList.remove("drop-target");
    if (!e.dataTransfer?.types.includes(DRAG_MIME)) return;
    e.preventDefault();
    const got = decodeDrag(e.dataTransfer.getData(DRAG_MIME));
    if ("error" in got) return toast(`✕ ${got.error}`);
    // on a cell or a leaf: docked there; on empty canvas: today's landing
    void dock.dropped(got.items, e.clientX, e.clientY);
  });

  // ESC LEAVES FULL VIEW, unless the keyboard is in an editor (a terminal, a text field)
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && cellMenuEl !== null) {
      closeCellMenu();
      return;
    }
    if (e.key !== "Escape") return;
    const t = (document.activeElement as HTMLElement | null)?.shadowRoot?.activeElement ?? document.activeElement;
    const el = t as HTMLElement | null;
    const typing = el !== null && (el.isContentEditable || el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.closest(".xterm") !== null);
    const id = escapes(m, vs.shown(innerWidth), document.querySelector(".action-popup") !== null, typing);
    if (id === null) return;
    e.preventDefault();
    controls.max(id);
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

  // THE DEBUG PAGE HOOK (#922): debug builds only. The import is inside the branch, so a release
  // pack, which drops the branch, never bundles `page_hook.ts`.
  if (FANTASTIC_DEBUG) {
    const { installPageHook } = await import("./page_hook.ts");
    installPageHook(window, {
      canvas: CANVAS,
      cells: () => [...m.cells.values()],
      order: () => m.order,
      frames: () => [...frames.keys()],
      picked: () => m.picked,
      chosenMode: () => vs.mode(),
      shownMode: (width) => vs.shown(width),
      skin: () => skinNow().name,
      openFiles: filesShown,
      setSkin: (name) => {
        adopt({ ...m, skin: name });
        draw();
      },
      setMode: (mode) => vs.set(mode),
    });
  }
}
