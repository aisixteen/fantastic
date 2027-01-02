import { FANTASTIC_DEBUG } from "../../debug.js";
import { drawFrameHead, frameHtml } from "./cell_frame.js";
import { faceIn, icon } from "../../client/face.js";
import { canGlide, cellAt, chosenDrawn, drawFar, emptyText, glideAlong, mountLight, onChoose, oncePressed, scrollIsCamera, seeThrough } from "./canvas_light.js";
import { addHere } from "./add_here.js";
import { onNextQuestion } from "./next_question.js";
import { CANVAS_CSS } from "./styles.js";
import { inPlace } from "./scroll_places.js";
import { PROGRAMS_ARGV, codingOf, openActionPopup, withCoding } from "./action_popup.js";
import { onMac } from "./viewer.js";
import { CELL_MENU, closeIntent } from "./cell_menu.js";
import { trackDrag } from "./frame_controls.js";
import { MODE_NAMES, SIDEBAR_TOPIC, VIEW_MODES, effectiveMode, fitSelect } from "./view_mode.js";
import { DROP_SLOT, cellsCame, hostOpenOf, openedBar, landSteps, makeOf, mcpMake, menuAt, presetsOf, groupPresetOf, namedBy, pressedOf, remade, sideHidden, listsLabel, sideOverlayOf, titleOf, wentWith } from "./canvas_state.js";
import { CanvasVM } from "./canvas_vm.js";
import { mountFileHistory } from "./opened_file.js";
import { createDocking } from "./dock_page.js";
import { mountCutText } from "./cut_text.js";
import { DRAG_MIME, boxCentre, decodeDrag, dropPlan, openedItems, worldAt } from "../files/drag.js";
import { fileOpened, filesShown, renderFileTrees, setFilesDeps } from "../files/files_deps.js";
import { pageStat } from "../files/page_stat.js";
import { pagePicture } from "../files/page_picture.js";
import { mountFiles } from "../files/files_view.js";
import { themeButton } from "../skin/theme_button.js";
import { mountPreview } from "../preview/preview_view.js";
import { mountBackground } from "../backgrounds/background_view.js";
import { KERNEL, Renderers } from "../../client/renderers.js";
import { effect, untracked } from "../../client/vm.js";

// THE CANVAS PAGE: one canvas, opened by URL, everything else inside it. The
// canvas AGENT (Rust, `canvas.tools`) holds the truth — its children are the
// cells, its state in `user/memory` places them — and the page draws it: the
// `state` verb once, then the canvas's own events (`frame`, `redraw`, `drop`,
// `canvas`). Every frame control is a verb of the canvas (`frame_controls.js`);
// the page holds no records, no grants, no agents. A frame's body is its agent's
// RENDERER, in a shadow root (`client/renderers.js`); with none, the agent's name.
// What the page decides is the canvas's view-model (`canvas_vm.js`, its rules `canvas_state.js`):
// this file is its VIEW. It reads the page into the view-model's commands and draws the
// view-model's signals in effects. The DOM, the pan / zoom, the frame and its buttons are as they were.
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
  "theme",
  "view:",
  "side-open",
  "side-scrim",
  "full-hint",
  "frame",
  "cell-menu",
  "menu:",
];

/** The canvas page: `o` is {ws, bus, canvas, mount, state, lists?, open?, skin, background} (`lists`: the canvas has the
 *  lists beside it and the view switch; false: it is the free canvas alone, #1366; `skin`,
 *  `background`, `terminal` (mounts the page's terminal) and `gl` (the GL host owner) are the
 *  page's pieces, owned by the entrypoint). */
export async function mountCanvas(o) {
  const { ws, bus, mount, skin, background, terminal, gl } = o;
  const CANVAS = o.canvas;
  const store = (() => {
    try {
      return localStorage;
    } catch {
      return null;
    }
  })();
  const LISTS = o.lists !== false;
  const vm = new CanvasVM({ kernel: ws, canvas: CANVAS, bus, storage: store, clock: globalThis, width: innerWidth, pane: { width: innerWidth, height: innerHeight }, lists: LISTS, glides: canGlide });
  const controls = vm.controls;
  const ask = (payload) => vm.ask(payload);
  const toast = (t) => vm.toast(t);

  // the background is drawn only under the page's own backdrop (the skin's)
  effect(() => {
    background.backdrop(skin.backdrop.value === "web");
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
  const light = mountLight(canvas);
  canvas.append(emptyText(vm), world);
  // THE SWITCH `fit | col | spatial` (#905), over the pane's upper right corner: one button a mode
  const switchEl = document.createElement("div");
  switchEl.className = "view-switch";
  switchEl.dataset["part"] = "view-switch";
  switchEl.setAttribute("role", "group");
  switchEl.setAttribute("aria-label", "view");
  const switchBtns = new Map();
  for (const mode of VIEW_MODES) {
    const b = document.createElement("button");
    b.type = "button";
    b.dataset["mode"] = mode;
    b.dataset["part"] = `view:${mode}`;
    b.textContent = MODE_NAMES[mode];
    b.addEventListener("click", () => vm.setMode(mode));
    switchBtns.set(mode, b);
    switchEl.appendChild(b);
  }
  canvas.appendChild(switchEl);
  effect(() => {
    const sw = vm.switchState.value;
    for (const [mode, b] of switchBtns) b.setAttribute("aria-pressed", String(sw.pressed[mode]));
    switchEl.hidden = sw.hidden;
    canvas.dataset["view"] = sw.view;
  });
  const theme = themeButton(skin, toast);
  theme.dataset["part"] = "theme";
  canvas.appendChild(theme);
  // THE PAGE: the sidebar (kernels | agents) beside the canvas, which takes what is left
  const page = document.createElement("div");
  page.id = "page";
  page.classList.toggle("lists", LISTS);
  const side = document.createElement("div");
  side.id = "side";
  side.hidden = true;
  // the lists opened over a phone's page: a press beside them closes them
  const scrim = document.createElement("div");
  scrim.id = "scrim";
  scrim.dataset["part"] = "side-scrim";
  scrim.addEventListener("click", () => vm.toggleSide());
  page.append(side, scrim, canvas);
  mount.appendChild(page);
  // the label of an agent viewed full: "<name> · press Esc to return to the canvas"
  const fullHint = document.createElement("div");
  fullHint.className = "full-hint";
  fullHint.dataset["part"] = "full-hint";
  fullHint.hidden = true;
  const fullName = document.createElement("b");
  fullHint.append(fullName, " · press ", Object.assign(document.createElement("kbd"), { textContent: "Esc" }), " to return to the canvas");
  canvas.appendChild(fullHint);
  // THE TOASTS: what the canvas refused, said for a while
  const toastEls = new Map();
  effect(() => {
    const now = vm.toasts.value;
    for (const t of now) {
      if (toastEls.has(t.id)) continue;
      const el = document.createElement("div");
      el.className = "canvas-toast";
      el.textContent = t.text;
      document.body.appendChild(el);
      toastEls.set(t.id, el);
    }
    for (const [id, el] of [...toastEls]) {
      if (now.some((t) => t.id === id)) continue;
      el.remove();
      toastEls.delete(id);
    }
  });

  // a cut text the pointer rests on is shown whole, in the sidebar's lists and in every view (#1364)
  mountCutText(window);

  // ─── view: zoom + pan (DOM transform on .canvas-world; GL camera locked) ──
  // the canvas pane and the tab, measured into the view-model (the plan follows them)
  const measured = () => vm.resized(innerWidth, { width: canvas.clientWidth, height: canvas.clientHeight });
  effect(() => {
    const c = vm.camera.value;
    // WHOLE PIXELS (owner 2026-10-13, the flicker)
    world.style.transform = `translate(${Math.round(c.ox)}px, ${Math.round(c.oy)}px) scale(${c.z})`;
    light.dots(c);
    gl.now()?.applyCamera();
  });

  drawFar(canvas, world, vm);
  // The GL host (shared THREE renderer/scene) is made on the first GL part, so a
  // canvas that draws none never loads three.
  const ensureGlHost = () => {
    return gl.ensure({
      bg,
      camera: () => vm.camera.value,
      box: () => canvas.getBoundingClientRect(),
    });
  };
  // the sidebar is drawn once it is mounted; in the phone-wide column (a tab under 768px draws the canvas edge to
  // edge) only when its button opened it, over the column (#1288)
  let sideMounted = false;
  const sideBtn = document.createElement("button");
  sideBtn.type = "button";
  sideBtn.className = "side-open";
  sideBtn.dataset["part"] = "side-open";
  sideBtn.innerHTML = `${icon("list")}<i hidden></i>`;
  effect(() => {
    const n = vm.asking.value;
    sideBtn.lastElementChild.hidden = n === 0;
    sideBtn.lastElementChild.textContent = String(n);
    sideBtn.setAttribute("aria-label", listsLabel(n));
  });
  sideBtn.addEventListener("click", () => vm.toggleSide());
  canvas.appendChild(sideBtn);
  const showSide = () => {
    const width = vm.width.value;
    const open = vm.sideOpen.value;
    const o = sideOverlayOf(sideMounted, width, open);
    side.hidden = sideHidden(sideMounted, width, open);
    side.classList.toggle("over", o.over);
    scrim.hidden = !o.scrim;
    sideBtn.hidden = o.button.hidden;
    sideBtn.setAttribute("aria-expanded", String(o.button.pressed));
  };
  effect(showSide);
  const refit = () => {
    measured();
    gl.now()?.resize();
    gl.now()?.applyCamera();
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
  let restTimer;
  const moving = () => {
    canvas.classList.add("moving");
    clearTimeout(restTimer);
    restTimer = setTimeout(() => canvas.classList.remove("moving"), 200);
  };
  // THE CAMERA ON ITS WAY: a few frames, then nothing
  effect(() => {
    vm.glide.value;
    untracked(() => glideAlong(vm, moving));
  });

  let ticking = false;
  const tick = () => {
    ticking = false;
    const box = canvas.getBoundingClientRect();
    if (vm.zoomTick({ x: box.width / 2, y: box.height / 2 })) {
      moving();
      zoomSoon();
    }
  };
  const zoomSoon = () => {
    if (ticking) return;
    ticking = true;
    requestAnimationFrame(tick);
  };
  effect(() => {
    vm.zoomTarget.value;
    untracked(zoomSoon);
  });
  canvas.addEventListener(
    "wheel",
    (e) => {
      if (!vm.zooms(cellAt(e) !== null)) return;
      e.preventDefault();
      // BACK TO 1 EXACTLY (owner 2026-10-13, the flicker): `wheelZoom` snaps to 1
      const box = canvas.getBoundingClientRect();
      vm.wheel(e.deltaY, { x: e.clientX - box.left, y: e.clientY - box.top });
    },
    { passive: false },
  );
  onChoose(canvas, vm);
  scrollIsCamera(canvas, vm);
  canvas.addEventListener("mousedown", (e) => {
    if (!vm.pans(cellAt(e) !== null)) return;
    if (e.button !== 0 && e.button !== 1) return;
    e.preventDefault();
    const sx = e.clientX;
    const sy = e.clientY;
    const { ox: ox0, oy: oy0 } = vm.camera.value;
    let engaged = e.button === 1;
    const move = (ev) => {
      const dx = ev.clientX - sx;
      const dy = ev.clientY - sy;
      if (!engaged && dx * dx + dy * dy > 16) {
        engaged = true;
        canvas.classList.add("panning");
      }
      if (engaged) {
        moving();
        vm.panTo(ox0 + dx, oy0 + dy);
      }
    };
    const up = () => {
      canvas.classList.remove("panning");
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  });
  const screenToWorld = (clientX, clientY) => worldAt(clientX, clientY, canvas.getBoundingClientRect(), vm.camera.value);

  // ─── THE PAGE SERVICES a renderer uses (`ctx.page`) ───────────────
  // the agents this page placed just now: their first start is due (a terminal)
  const placing = new Set();
  const placedNow = new Map();
  const reconnects = new Set();
  ws.onOpen(() => {
    // the socket came back: the state again, the docks' layouts, then whoever re-attaches
    vm.reload();
    dock.reread();
    for (const fn of [...reconnects]) fn();
  });
  const services = {
    terminal: (ctx) =>
      terminal(ctx, {
        choice: () => vm.terminal.value,
        // fn() on each CHANGE of the terminal choice (not the first read)
        onChoice: (fn) => {
          let first = true;
          return effect(() => {
            vm.terminal.value;
            if (first) first = false;
            else untracked(fn);
          });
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
    gl: (ctx, part) => {
      let gone = false;
      const key = `part:${ctx.id}`;
      seeThrough(ctx.root?.host);
      void ensureGlHost().then((h) => {
        if (!gone) h.installPart(key, part, { agent_id: ctx.id, call: ctx.agent.call, on: ctx.agent.on, bus: ctx.bus });
      });
      return () => {
        gone = true;
        gl.now()?.removeView(key);
      };
    },
    // a view group's own view (#1099): its layout, drawn as a dock
    dock: (ctx) => dock.service(ctx),
    files: (ctx, opts) => mountFiles(ctx, opts),
    preview: (ctx, opts) => mountPreview(ctx, opts),
    // is a path there (#1374): the agents list's own listing, asked by the page
    stat: (paths) => stat(paths),
    // a picture file's bytes for a card's small picture (#1374), read through a folder view of this canvas
    picture: (path) => picture(path),
    onReconnect: (fn) => {
      reconnects.add(fn);
      return () => reconnects.delete(fn);
    },
    get skin() {
      return skin.text.value;
    },
  };
  // ctx.fit keeps a frame where the canvas holds it and asks for the new w/h
  const placeOf = (id) => {
    const p = vm.model.value.cells.get(id)?.place;
    return p === undefined ? null : { x: p.x, y: p.y };
  };
  // THE PAGE HOST'S OPEN: a path is this page's to open (#1374, `openPath`), an agent the entrypoint's
  const renderers = new Renderers({ calls: ws, bus, canvas: CANVAS, services, placeOf, open: hostOpenOf(o.open, (t) => openPath(t)) });
  // a renderer the canvas says came again (its `redraw`): every frame of it mounts the new module
  effect(() => {
    const r = vm.remount.value;
    if (r !== null) void renderers.redraw(r.id);
  });

  // THE CANVAS'S PRESETS (its `presets` verb): the records a pick or a drop makes, and the
  // sidebar's id and the coding agents' finder's id as the canvas's own record names them
  // (#920). Asked when needed; the page holds none of its own.
  const presets = async () => presetsOf(await ws.call(CANVAS, { type: "presets" }));
  // THE CODING AGENTS: found once, when the '+' first opens (the finder runs its one line
  // through the person's login shell), and kept for every later open. A refused or failed
  // run keeps nothing: the next open asks again.
  let coding = undefined;
  let finding = null;
  const findCoding = (finder) =>
    (finding ??= ws.run(finder, PROGRAMS_ARGV).then((r) => {
      const lines = r !== null && typeof r === "object" ? r["lines"] : undefined;
      if (!Array.isArray(lines)) {
        finding = null;
        return undefined;
      }
      coding = codingOf(lines);
      return coding;
    }));
  /** the sidebar's id, once the presets named it */
  let sidebar = null;
  // is a path there: asked of the agents list (the page's file list), once it said it is ready
  const stat = pageStat({
    lists: LISTS,
    list: () => vm.whenList(),
    reflect: (id) => ws.reflect(id),
    call: (id, payload) => ws.call(id, payload),
    filesId: async () => (await presets())?.records?.file?.["bridge"],
  });
  const picture = pagePicture({
    view: (dir) => vm.readerOf(dir, presets),
    call: (id, payload) => ws.call(id, payload),
    url: (bytes, type) => URL.createObjectURL(new Blob([bytes], { type })),
    revoke: (url) => URL.revokeObjectURL(url),
    on: (id, fn) => ws.watch(id, fn),
    onReconnect: services.onReconnect,
    gone: (id) => !vm.model.value.cells.has(id),
  });
  // ─── the sidebar: the agent the presets name, its own renderer, when the page may draw it ───
  // until it is known whether a list comes, a view that asks for an agent's picture (`ctx.page.face`) is told nothing yet
  // with no list the canvas's own pictures stand by a sender's name
  const faces = faceIn(() => vm.model.value.cells, () => renderers.heads.value);
  renderers.awaitList();
  void (async () => {
    const id = LISTS ? (await presets())?.sidebar : undefined;
    if (id === undefined) return renderers.noList(faces);
    sidebar = id;
    const r = await ws.call(KERNEL, { type: "renderer", id });
    if (r === null || typeof r !== "object" || typeof r["source"] !== "string") return renderers.noList();
    sideMounted = true;
    showSide();
    await renderers.mount(id, side, { name: id, hasRenderer: true });
  })().catch((e) => (renderers.noList(), console.error("[canvas] the sidebar did not draw:", e)));

  // ─── frames ──────────────────────────────────────────────────────
  const frames = new Map();
  const boxOf = (el) => ({ x: parseFloat(el.style.left), y: parseFloat(el.style.top), w: parseFloat(el.style.width), h: parseFloat(el.style.height) });
  const same = (a, b) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;
  const setBox = (el, b) => {
    el.style.left = `${b.x}px`;
    el.style.top = `${b.y}px`;
    el.style.width = `${b.w}px`;
    el.style.height = `${b.h}px`;
  };

  const startDrag = (e, id, el) => {
    e.preventDefault();
    el.classList.add("dragging");
    document.body.classList.add("dragging-frame");
    const origin = boxOf(el);
    // over another cell the zone shows (#1099); a drop there docks it, and the cell does not move
    const move = dock.dragCell(e, id, (b) => controls.moved(id, b));
    trackDrag(window, e.clientX, e.clientY, origin, vm.camera.value.z, null, (b) => setBox(el, b), (b) => {
      el.classList.remove("dragging");
      document.body.classList.remove("dragging-frame");
      // ONE move, when the drag ends — never per frame
      if (!same(b, origin)) move(b);
    });
  };
  const startResize = (e, id, el, corner) => {
    e.preventDefault();
    e.stopPropagation();
    el.classList.add("resizing");
    document.body.classList.add("dragging-frame");
    const origin = boxOf(el);
    trackDrag(window, e.clientX, e.clientY, origin, vm.camera.value.z, corner, (b) => setBox(el, b), (b) => {
      el.classList.remove("resizing");
      document.body.classList.remove("dragging-frame");
      if (!same(b, origin)) controls.moved(id, b);
    });
  };
  // THE AGENTS LIST SELECTS (bus topic `sidebar`, `select {id}`): fit shows it — the list's
  // `select` of THIS page, never another tab's, and never the canvas itself or an agent the page mounts
  bus.on(SIDEBAR_TOPIC, (msg, from, remote) => {
    // a click on a file's name, a row's open button or its drag out of the panel (none for any other message)
    for (const it of openedItems(msg, remote)) void vm.open(it, makeView).then(flash);
    const id = fitSelect(msg, from, remote, sidebar === null ? [CANVAS] : [CANVAS, sidebar]);
    if (id !== null) vm.select(id);
    // the list said `ready`: it is told the agent fit shows
    else if (!remote && from !== null && msg?.type === "ready") vm.listReady(from), dock.tell();
    vm.listAsks(msg, remote);
  });
  const drawHead = (el, c) => drawFrameHead(el, namedBy(c, renderers.agents.peek().get(c.id)), renderers.heads.peek().get(c.id));
  const drawChosen = chosenDrawn({ frames, vm, light, boxOf, heads: renderers.heads });
  // a view said something of its agent (`ctx.page.head`): the heads over it say it
  effect(() => {
    renderers.heads.value;
    renderers.agents.value;
    untracked(() => {
      for (const f of frames.values()) drawHead(f.el, f.cell);
    });
  });
  effect(() => {
    canvas.classList.toggle("lit", background.shown.value.light === true);
  });

  // THE FRAME: its head, its body (the renderer's shadow host), its card from far away and a handle on each corner
  const makeShell = (cell, key, rect, came = false) => {
    const el = document.createElement("div");
    el.className = "agent-frame";
    el.classList.toggle("came", came);
    // off once it has played: a frame moved in the DOM or shown again would play it again (what a view plays stays
    // in its shadow root)
    for (const end of ["animationend", "animationcancel"]) el.addEventListener(end, () => el.classList.remove("came"));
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
    const head = el.querySelector(".frame-head");
    for (const h of [head, el.querySelector(".far-card")])
      h.addEventListener("mousedown", (e) => {
        if (e.button !== 0) return; // a right click opens the head's menu
        if (e.target.closest(".actions")) return;
        startDrag(e, id, el);
      });
    // MINIMIZE TO ITS BAR (owner 2026-10-12): a double click on the head; again: back
    head.addEventListener("dblclick", (e) => {
      if (e.target.closest(".actions")) return;
      e.stopPropagation();
      controls.min(id);
    });
    const on = (sel, fn) =>
      el.querySelector(sel).addEventListener("click", (e) => {
        e.stopPropagation();
        fn(e);
      });
    on(".min", () => controls.min(id));
    on(".max", () => controls.max(id));
    on(".reload", () => void renderers.redraw(id)); // page-only: the renderer mounts again
    on(".lock", () => controls.lock(id, vm.model.value.cells.get(id)?.delete_lock !== true));
    // ✕ HIDES the frame; Shift+✕ deletes the agent (`cell_menu.js`)
    on(".close", (e) => {
      if (closeIntent(e.shiftKey) === "delete") vm.remove(id);
      else vm.hide(id);
    });
    for (const h of el.querySelectorAll(":scope > .resize-handle")) {
      h.addEventListener("mousedown", (e) => startResize(e, id, el, h.dataset.corner ?? "se"));
    }
    head.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openCellMenu(id, e.clientX, e.clientY);
    });
    const body = el.querySelector(".frame-body");
    // the frame's head says who the agent is: its view draws none of its own (`:host([data-host-head])`)
    body.toggleAttribute("data-host-head", true);
    // a guest (no cell here) is mounted under its own key: the page may hold that agent already (the sidebar)
    const f = { el, body, cell, key, unreg: dock.register(cell, el) };
    frames.set(id, f);
    void renderers.mount(id, body, { name: titleOf(cell), hasRenderer: cell.has_renderer }, key);
    return f;
  };
  const removeFrame = (id, gone = false) => {
    const f = frames.get(id);
    if (f === undefined) return;
    renderers.unmount(f.key, gone);
    f.unreg();
    f.el.remove();
    frames.delete(id);
  };

  // THE HEAD'S MENU (right-click, #133): one at a time, closed by a pick, a click outside it or Esc
  let cellMenuEl = null;
  const closeCellMenu = () => {
    cellMenuEl?.remove();
    cellMenuEl = null;
  };
  const openCellMenu = (id, x, y) => {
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
        if (item.intent === "hide") vm.hide(id);
        else vm.remove(id);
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
    if (cellMenuEl !== null && !cellMenuEl.contains(e.target)) closeCellMenu();
  });

  // ─── DRAWING the plan ────────────────────────────────────────────
  const applyRect = (el, r) => {
    if (r === undefined) return;
    el.style.left = `${r.x}px`;
    el.style.top = `${r.y}px`;
    el.style.width = `${r.width}px`;
    el.style.height = `${r.height}px`;
  };
  // the cells the canvas showed at the last drawing (`cellsCame`)
  let shownCells = null;
  const draw = (plan) => {
    dock.columns(plan.dock);
    const { shown, came } = cellsCame(shownCells, vm.model.value.cells);
    shownCells = shown;
    const members = plan.frames.map((v) => v.id);
    for (const v of plan.frames) {
      const f = frames.get(v.id);
      if (f === undefined) {
        makeShell(v.cell, v.key, v.rect, came.has(v.id));
        continue;
      }
      const was = f.cell;
      f.cell = v.cell;
      applyRect(f.el, v.rect);
      drawHead(f.el, v.cell);
      if (remade(was, f.key, v.cell, v.key)) {
        removeFrame(v.id);
        makeShell(v.cell, v.key, v.rect);
      }
    }
    for (const id of [...frames.keys()]) if (!members.includes(id)) removeFrame(id, wentWith(vm.model.value, id, frames.get(id).key));
    // DOM order follows the canvas's order (later on top) — moved only when it differs:
    // a moved node reloads what it holds (a renderer's <iframe>) and loses its scroll place (#1470)
    const want = members.map((id) => frames.get(id)?.el).filter((el) => el !== undefined);
    const have = [...world.children].filter((el) => el.classList.contains("agent-frame"));
    if (want.some((el, i) => have[i] !== el)) inPlace(want, () => want.forEach((el) => world.appendChild(el)));
    for (const v of plan.frames) {
      const f = frames.get(v.id);
      f.el.classList.toggle("minimized", v.minimized);
      f.el.classList.toggle("full", v.full);
      for (const [part, on] of pressedOf(v)) f.el.querySelector(`:scope > .frame-head [data-part="${part}"]`)?.setAttribute("aria-pressed", String(on));
      // the opened file beside the chat (#1374)
      f.el.classList.toggle("beside", v.id === plan.besideId);
      // what the opened file is drawn over stays mounted under it, unseen
      f.el.classList.toggle("covered", v.covered);
    }
    untracked(drawChosen);
    canvas.classList.toggle("file-over", plan.overId !== null);
    canvas.classList.toggle("full-view", plan.fullView);
    canvas.classList.toggle("fit", plan.fit);
    // the address names the cell viewed full (`#<id>`), and nothing once it is back (fit keeps none)
    if (typeof history !== "undefined" && location.hash !== plan.hash) history.replaceState(history.state, "", `${location.pathname}${location.search}${plan.hash}`);
    fullHint.hidden = plan.hint === null;
    if (plan.hint !== null) fullName.textContent = plan.hint;
    renderFileTrees();
  };

  // THE FLASH of a cell the camera centred
  const flash = (id) => {
    const f = id === null ? undefined : frames.get(id);
    if (f === undefined) return;
    f.el.classList.add("flash");
    setTimeout(() => f.el.classList.remove("flash"), 900);
  };
  // THE FILE TREE and THE PREVIEWER (page services) read the canvas through this
  const asRec = (c) => ({ id: c.id, parent_id: CANVAS, handler_module: c.handler_module, display_name: c.display_name });
  setFilesDeps({
    hostAgents: async () => [...vm.model.value.cells.values()].map(asRec),
    hostRecords: () => [...vm.model.value.cells.values()].map(asRec),
    // a tree cell reads ITS CANVAS through its `$parent`: the full tree below it
    reflectParent: () => ws.reflect(CANVAS, { tree: "all", detail: "full" }),
    cellsFor: (id) => (vm.model.value.cells.has(id) ? [id] : []),
    isHidden: (id) => vm.model.value.cells.get(id)?.place.hidden === true,
    moveTo: (id) => flash(vm.moveTo(id)),
    view: (id, focus) => flash(vm.view(id, focus)),
    viewed: () => vm.viewed.value,
    mac: onMac(),
    open: (id) => toast(`${id} is not on this canvas`),
    fresh: () => false,
    freshIds: () => [],
    deleteAgent: (id) => vm.remove(id),
    // the opened file's preview (#1374): Back, and another file of its card in its place
    back: () => void vm.back(),
    openAmong: (path) => void vm.openAmong(path, makeView).then(flash),
    mountAgentView: async (id, el) => {
      const off = renderers.embed(id, el);
      return { unmount: off };
    },
  });

  // ─── MAKING AGENTS ON THIS CANVAS (the popup, a drop) ────────────
  // every make carries its `meta`: the canvas places the frame there
  const make = (payload, argv) => {
    const p = ask(payload).then((r) => {
      const id = r?.["id"];
      if (typeof id === "string" && argv !== null) placedNow.set(id, argv);
      return id;
    });
    // the person made it: the camera shows it
    void p.then((id) => vm.added(id));
    placing.add(p);
    void p.finally(() => placing.delete(p));
    return p;
  };
  // the records a pick makes come from the presets the popup was opened with
  const onPick = (p, w, records) => {
    const r = makeOf(p, w, records);
    if ("refuse" in r) return toast(r.refuse);
    if ("payload" in r) return make(r.payload, r.argv);
    const mcp = mcpMake(prompt("The MCP server's endpoint"));
    if (mcp !== null) make(mcp, null);
  };
  // THE ACTION POPUP: a double click on empty canvas, or ⌘K / Ctrl-K at the pointer
  let pointer = null;
  const pointerAt = () => pointer ?? boxCentre(canvas.getBoundingClientRect());
  canvas.addEventListener("mousemove", (e) => {
    pointer = { x: e.clientX, y: e.clientY };
  });
  const openPopup = async (sx, sy) => {
    let w = screenToWorld(sx, sy);
    const got = await presets();
    openActionPopup({
      screenX: sx,
      screenY: sy,
      presets: withCoding(got, coding),
      // the first open: the coding tiles fill in when the finder answers
      ...(coding === undefined && got?.programs !== undefined ? { programs: findCoding(got.programs) } : {}),
      title: "Add to the canvas",
      onMove: (nx, ny) => {
        w = screenToWorld(nx, ny);
      },
      onPick: (p) => onPick(p, w, got?.records),
    });
  };
  canvas.addEventListener("dblclick", (e) => {
    if (cellAt(e) !== null) return;
    void openPopup(e.clientX, e.clientY);
  });

  // items landing at a screen point: several sit around it, one slot each (no two overlap); the agents made for them
  const land = async (items, x, y) => {
    const plan = dropPlan(items, x, y, canvas.getBoundingClientRect(), vm.camera.value, DROP_SLOT);
    const made = [];
    for (const step of await landSteps(vm.model.value, plan, presets)) {
      if (step.kind === "say" || step.kind === "stop") toast(step.text);
      else if (step.kind === "make") made.push(make(step.payload, null));
      else {
        if (step.show) controls.show(step.id);
        controls.moved(step.id, step.box);
      }
    }
    return Promise.all(made);
  };

  // the view of a file or folder the agents list opens (`vm.open`): a tree drop at the canvas's centre
  const makeView = async (it) => {
    const at = boxCentre(canvas.getBoundingClientRect());
    return (await land([it], at.x, at.y))[0];
  };

  // A RENDERER OPENS A PATH (`ctx.page.open({path, dir?, among?, line?})`, #1374: a chat's Open button, its files card).
  // A file: its view, beside the chat that asked or in its place, with Back in its preview, at `line`. A folder (`dir`): shown in
  // the page's file list (`vm.openPath`).
  const openPath = (t) => void vm.openPath(t, makeView).then(flash);
  // THE OPENED FILE (#1374): its preview is told (Back, its place among its card's files, its line), and the browser's history
  // holds one entry while a file is open, so the browser's own Back closes it as the button does (`opened_file.js`)
  effect(() => fileOpened(openedBar(vm.opened.value)));
  mountFileHistory(window, vm);

  // VIEW GROUPS (#1099): the docks' layouts, the drops on a cell and the column view as a dock (`dock_page.js`)
  const dock = createDocking({
    ws,
    canvas: CANVAS,
    store,
    el: canvas,
    cells: () => vm.model.value.cells,
    ask,
    toast,
    embed: (id, el) => renderers.embed(id, el),
    said: (id) => renderers.heads.value.get(id),
    lists: LISTS,
    tail: (host) => addHere(host, LISTS, (x, y) => void openPopup(x, y)),
    land,
    redraw: () => vm.dockedNow(dock.track(vm.model.value.cells)),
    tell: (marks) => bus.post(SIDEBAR_TOPIC, { type: "groups", marks }),
    group: async () => groupPresetOf(await presets()),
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
    if (canvas.contains(e.relatedTarget)) return;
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
    const el = document.activeElement?.shadowRoot?.activeElement ?? document.activeElement;
    const typing = el !== null && (el.isContentEditable || el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.closest(".xterm") !== null);
    if (vm.escape(document.querySelector(".action-popup") !== null, typing)) e.preventDefault();
  });
  window.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      void openPopup(pointerAt().x, pointerAt().y);
    }
  });

  onNextQuestion({ heads: () => renderers.heads.peek(), at: () => vm.at.value ?? vm.viewed.value, go: (id) => flash(vm.moveTo(id)) });
  effect(() => {
    const to = vm.toLeaf.value;
    untracked(() => oncePressed(() => dock.show(to?.id)));
  });

  vm.took(o.state);
  measured();
  // the cells the view groups draw follow the cells; the plan is drawn on each change
  effect(() => {
    const cells = vm.model.value.cells;
    untracked(() => vm.dockedNow(dock.track(cells)));
  });
  effect(() => {
    const plan = vm.plan.value;
    untracked(() => draw(plan));
  });
  effect(() => {
    document.title = vm.title.value;
  });
  mountBackground(bg, background, { gl: ensureGlHost, glNow: gl.now });

  // THE DEBUG PAGE HOOK (#922): debug builds only. The import is inside the branch: a release
  // page does not serve `page_hook.js`, and never asks for it.
  if (FANTASTIC_DEBUG) {
    const { installPageHook } = await import("./page_hook.js");
    installPageHook(window, {
      canvas: CANVAS,
      cells: () => [...vm.model.value.cells.values()],
      order: () => vm.model.value.order,
      frames: () => [...frames.keys()],
      picked: () => vm.model.value.picked,
      chosenMode: () => vm.chosenMode.value,
      shownMode: (width) => effectiveMode(vm.chosenMode.value, width),
      skin: () => skin.name.value,
      skins: () => skin.stock.value.map((s) => s.name),
      openFiles: filesShown,
      setSkin: (name) => {
        const why = skin.pick(name);
        if (why !== null) console.error(`[canvas] ${why}`);
      },
      setMode: (mode) => vm.setMode(mode),
    });
  }
  return vm;
}
