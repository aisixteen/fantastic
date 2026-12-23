import { ViewModel, batch, computed, signal, untracked } from "../../client/vm.js";
import { frameControls } from "./frame_controls.js";
import { SIDEBAR_TOPIC, effectiveMode, isMode, readMode, writeMode } from "./view_mode.js";
import { layoutFor } from "./layout.js";
import {
  EMPTY,
  centreOn,
  deleted,
  escapes,
  fitPicked,
  heard,
  layoutCamera,
  listTold,
  modelOf,
  moveToOf,
  namedAs,
  planOf,
  showsItem,
  stateOf,
  switchOf,
  viewOf,
  viewedOf,
  wheelZoom,
  zoomStep,
} from "./canvas_state.js";
import { zoomAbout } from "../files/drag.js";

// THE CANVAS'S VIEW-MODEL (#1100, MVVM; the rules are `canvas_state.js`, pure). The canvas agent
// holds the truth: its `state` reply, then its own events (`frame`, `redraw`, `drop`, `canvas`)
// feed `model`; every frame control is one of its verbs. `canvas.js` draws it.
//
//   inputs     model (the canvas as its reply and events say, and fit's pick), docked (the
//              members the view groups draw), mode (the view switch's choice, kept in storage),
//              width and pane (the tab's width, the canvas pane's box), camera and zoomTarget,
//              title, toasts, sideOpen (the lists opened over the column under 768px, #1288)
//   outputs    shownMode, narrow (under 768px), plan (what is drawn: `planOf`), switchState, terminal,
//              viewed (the agent the page shows)
//   commands   took(state), heard(event), select(id), remove(id), setMode(mode), resized(...), toggleSide(),
//              wheel(deltaY), zoomTick(centre), panTo(ox, oy), reveal(r), moveTo(id),
//              view(id, focus), open(item, make), escape(popupOpen, typing), listReady(from), toast(text), and the
//              frame controls (`controls`: move, lock, hide, show, min, max, delete)
//   services   kernel (the page's socket: call, reflect, watch), canvas (its id), bus, storage, clock
//
// What a reply or an event leaves for the page to do beyond drawing (a renderer to mount again)
// is `remount` ({id, n}: n counts them, so the same id twice is two).

/** How long a toast is shown, ms. */
export const TOAST_MS = 6000;

export class CanvasVM extends ViewModel {
  model = signal(EMPTY);
  docked = signal(EMPTY.docked);
  mode;
  width;
  pane;
  camera = signal({ z: 1, ox: 0, oy: 0 });
  zoomTarget = signal(1);
  title = signal("");
  toasts = signal([]);
  remount = signal(null);
  sideOpen = signal(false);

  shownMode = computed(() => effectiveMode(this.mode.value, this.width.value));
  narrow = computed(() => layoutFor(this.width.value) === "column");
  plan = computed(() => planOf({ ...this.model.value, docked: this.docked.value }, this.shownMode.value, this.pane.value, this.narrow.value));
  switchState = computed(() => switchOf(this.mode.value, this.width.value));
  terminal = computed(() => this.model.value.terminal);
  viewed = computed(() => viewedOf(this.model.value, this.plan.value.fitId, this.canvas));

  #layoutShown = null;
  #beforeCol = null;
  #told = "";
  #listId = null;
  // the file or folder the agents list opened last and that is not shown yet ({key, id}), and all still opening
  #coming = null;
  #opening = new Set();
  #toastSeq = 0;

  constructor({ kernel, canvas, bus = null, storage = null, clock = globalThis, width = 1280, pane = { width: 1280, height: 800 } }) {
    super();
    this.kernel = kernel;
    this.canvas = canvas;
    this.bus = bus;
    this.storage = storage;
    this.clock = clock;
    this.mode = signal(readMode(storage, canvas));
    this.width = signal(width);
    this.pane = signal(pane);
    this.controls = frameControls((payload) => void this.ask(payload));
    this.own(kernel.watch(canvas, (p) => this.heard(p)));
    // COL TAKES THE CAMERA for its own; leaving it gives spatial back what it held before
    this.effect(() => {
      const layout = this.plan.value.layout;
      untracked(() => this.#layoutTo(layout));
    });
    // THE LIST HIGHLIGHTS WHAT FIT SHOWS when it was not clicked (at start, after a stale pick)
    this.effect(() => {
      this.plan.value;
      untracked(() => this.#tell());
    });
  }

  // ─── fed by replies and events ───

  /** The canvas's `state` reply (raw): the model again, fit's pick and the docked kept. */
  took(raw) {
    const s = stateOf(raw, this.canvas);
    batch(() => {
      this.model.value = modelOf(s, this.model.value.picked, this.model.value.docked);
      this.title.value = s.display_name;
      this.#showComing();
    });
  }

  /** One of the canvas's events. */
  heard(p) {
    const r = heard(this.model.value, p);
    batch(() => {
      if (r.model !== this.model.value) this.model.value = r.model;
      if (r.remount !== null) this.remount.value = { id: r.remount, n: (this.remount.value?.n ?? 0) + 1 };
      this.#showComing();
    });
  }

  /** The members the view groups draw now (member -> group). */
  dockedNow(docked) {
    this.docked.value = docked;
  }

  /** One of the canvas's verbs; a refusal is said as a toast and answers null. */
  async ask(payload) {
    const r = await this.kernel.call(this.canvas, payload);
    if (r !== null && typeof r === "object" && typeof r["error"] === "string") {
      this.toast(`✕ ${r["error"]}`);
      return null;
    }
    return r;
  }

  /** The canvas's state again (the socket came back). */
  reload() {
    void this.kernel.call(this.canvas, { type: "state" }).then((r) => {
      if (this.disposed) return;
      try {
        this.took(r);
      } catch (e) {
        this.toast(`✕ ${e.message}`);
      }
    });
  }

  // ─── the person's commands ───

  /** The agents list picked `id`: fit shows it. */
  select(id) {
    this.#coming = null;
    this.model.value = fitPicked(this.model.value, id, this.shownMode.value, this.narrow.value).model;
    // a guest picked under 768px opens as the column (#1288): the lists opened over it close, so it shows
    if (this.sideOpen.value && this.plan.value.fitId === id) this.sideOpen.value = false;
  }

  /** The lists' button under 768px (#1288): the lists open over the column, or close. */
  toggleSide() {
    this.sideOpen.value = this.narrow.value && !this.sideOpen.value;
  }

  /** Delete `id`'s agent (Shift+✕, the head's menu): a locked one is said, not sent. */
  remove(id) {
    const r = deleted(this.model.value, id, this.shownMode.value, this.narrow.value);
    if ("refuse" in r) return this.toast(r.refuse);
    this.controls.delete(id);
    // a deleted guest: fit falls back to the first cell
    this.model.value = r.model;
  }

  /** The view switch: a mode chosen is kept (storage) and drawn; the same mode again is no change. */
  setMode(next) {
    if (!isMode(next) || next === this.mode.value) return;
    writeMode(this.storage, this.canvas, next);
    this.mode.value = next;
  }

  /** The tab's width and the canvas pane's box, as the page measured them. */
  resized(width, pane) {
    batch(() => {
      if (width !== this.width.value) this.width.value = width;
      // the lists open over the column only under 768px: a wider tab closes them
      if (!this.narrow.value && this.sideOpen.value) this.sideOpen.value = false;
      const p = this.pane.value;
      if (p.width !== pane.width || p.height !== pane.height) this.pane.value = pane;
    });
  }

  /** A wheel turn over the empty canvas: the zoom the camera moves to. */
  wheel(deltaY) {
    this.zoomTarget.value = wheelZoom(this.zoomTarget.value, deltaY);
  }

  /** One animation step of the zoom about `centre` (pane px); true while it still moves. */
  zoomTick(centre) {
    const c = this.camera.value;
    const target = this.zoomTarget.value;
    if (c.z === target) return false;
    this.camera.value = { ...c, ...zoomAbout(c, centre, zoomStep(c.z, target)) };
    return true;
  }

  /** The camera panned to (ox, oy). */
  panTo(ox, oy) {
    this.camera.value = { ...this.camera.value, ox, oy };
  }

  /** A camera move the tree asks for (`moveToOf` / `viewOf`): fit picks, a full view maxes, else
   *  the camera centres the rect. Returns the id to flash, or null. */
  reveal(r) {
    if (r.kind === "none") return null;
    if (r.kind === "pick") {
      this.select(r.id);
      return null;
    }
    if (r.show) this.controls.show(r.id);
    if (r.kind === "full") {
      if (r.max) this.controls.max(r.id);
      return null;
    }
    const c = this.camera.value;
    this.camera.value = { ...c, ...centreOn(r.rect, this.pane.value, c.z) };
    return r.id;
  }

  moveTo(id) {
    return this.reveal(moveToOf({ ...this.model.value, docked: this.docked.value }, this.shownMode.value, id, this.plan.value.rects));
  }

  view(id, focus) {
    return this.reveal(viewOf({ ...this.model.value, docked: this.docked.value }, this.shownMode.value, id, focus, this.plan.value.rects));
  }

  /** The agents list opens the file or folder `it`: the view of it this canvas has, else the one `make(it)` makes,
   *  is shown (`moveTo`) once its cell is here, unless the person picked something else meanwhile. Asked for again
   *  while it opens, it is the same one. Returns the id to flash, or null. */
  async open(it, make) {
    const key = `${it.kind}:${it.path}`;
    this.#coming = { key, id: null };
    if (this.#opening.has(key)) return null;
    this.#opening.add(key);
    try {
      const id = (await this.#viewOf(it)) ?? (await make(it));
      if (this.#coming?.key !== key) return null;
      this.#coming.id = id;
      return this.#showComing();
    } finally {
      this.#opening.delete(key);
    }
  }

  /** Esc: the cell viewed full goes back (none while the popup is open or the keyboard types). */
  escape(popupOpen, typing) {
    const id = escapes(this.model.value, this.shownMode.value, popupOpen, typing);
    if (id === null) return false;
    this.controls.max(id);
    return true;
  }

  /** The agents list `from` said it is ready: it is told what fit shows. */
  listReady(from) {
    this.#told = "";
    this.#tell(from);
  }

  /** Say `text` for a while. */
  toast(text) {
    const id = ++this.#toastSeq;
    this.toasts.value = [...this.toasts.value, { id, text }];
    this.clock.setTimeout(() => {
      this.toasts.value = this.toasts.value.filter((t) => t.id !== id);
    }, TOAST_MS);
  }

  // ─── inside ───

  async #viewOf(it) {
    for (const id of namedAs(this.model.value, it.path)) if (showsItem(await this.kernel.reflect(id, { tree: "none" }), it)) return id;
    return null;
  }

  #showComing() {
    const id = this.#coming?.id;
    if (!this.model.value.cells.has(id)) return null;
    this.#coming = null;
    return this.moveTo(id);
  }

  #layoutTo(layout) {
    const cam = layoutCamera(this.#layoutShown, layout, { ...this.camera.value }, this.#beforeCol);
    this.#beforeCol = cam.before;
    this.#layoutShown = layout;
    batch(() => {
      this.camera.value = cam.view;
      if (cam.zoom !== null) this.zoomTarget.value = cam.zoom;
    });
  }

  #tell(to = this.#listId) {
    if (to === null || this.bus === null) return;
    this.#listId = to;
    const plan = this.plan.value;
    const r = listTold(this.model.value, plan.fitId, plan.mode === "fit", this.#told);
    this.#told = r.told;
    if (r.selected !== null) this.bus.post(SIDEBAR_TOPIC, { type: "restore", to, state: { selected: r.selected } });
  }
}
