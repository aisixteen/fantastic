import { ViewModel, batch, computed, signal, untracked } from "../../client/vm.js";
import { frameControls } from "./frame_controls.js";
import { SIDEBAR_TOPIC, effectiveMode, isMode, readMode, writeMode } from "./view_mode.js";
import { layoutFor } from "./layout.js";
import {
  EMPTY,
  FAR,
  closedOf,
  deleted,
  escapes,
  fitPicked,
  heard,
  layoutCamera,
  listTold,
  dockShown,
  modelOf,
  moveToOf,
  namedAs,
  openedOf,
  pathAsk,
  readerMake,
  followed,
  revealed,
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
//              title, toasts, sideOpen (the lists opened over the column under 768px, #1288), chosen (the
//              cell the person is at on the free canvas, #1366), glide (the camera on its way: {from, to}),
//              toLeaf (the column a pick goes to: {id, n}),
//              lists (whether this canvas has the lists beside it; without them it is the free canvas alone)
//   outputs    shownMode, narrow (under 768px), plan (what is drawn: `planOf`), switchState, terminal,
//              asking (the questions open to the person, as the agents list counts them),
//              viewed (the agent the page shows), opened (the file opened and what was before it, #1374),
//              at (the chosen cell while it is shown), far (the cells are cards), empty (nothing is on the canvas)
//   commands   took(state), heard(event), select(id), remove(id), setMode(mode), resized(...), toggleSide(), listAsks(msg, remote),
//              wheel(deltaY, at), zoomTick(centre), panTo(ox, oy), scrolled(x, y), glideTick(p), choose(id), added(id), reveal(r), moveTo(id),
//              view(id, focus), open(item, make, how), openPath(target, make), openAmong(path, make), back(), readerOf(dir, presets), hide(id), escape(popupOpen, typing), listReady(from), whenList(), toast(text), and the
//              frame controls (`controls`: move, lock, hide, show, min, max, delete)
//   services   kernel (the page's socket: call, reflect, watch), canvas (its id), bus, storage, clock
//
// What a reply or an event leaves for the page to do beyond drawing (a renderer to mount again)
// is `remount` ({id, n}: n counts them, so the same id twice is two).

/** How long a toast is shown, ms. */
export const TOAST_MS = 6000;

/** The raw cell `c`, not hidden when its view is one of `shown` (a Map or a Set of ids). */
const shownCell = (c, shown) => (shown.has(c?.["id"]) ? { ...c, place: { ...c["place"], hidden: false } } : c);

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
  asking = signal(0);
  chosen = signal(null);
  glide = signal(null);
  toLeaf = signal(null);

  chosenMode = computed(() => (this.lists ? this.mode.value : "spatial"));
  shownMode = computed(() => effectiveMode(this.chosenMode.value, this.width.value));
  narrow = computed(() => layoutFor(this.width.value) === "column");
  plan = computed(() => planOf({ ...this.model.value, docked: this.docked.value }, this.shownMode.value, this.pane.value, this.narrow.value));
  switchState = computed(() => switchOf(this.chosenMode.value, this.width.value, this.lists));
  terminal = computed(() => this.model.value.terminal);
  viewed = computed(() => viewedOf(this.model.value, this.plan.value.fitId, this.canvas));
  /** the file opened from a chat or the file list (`canvas_state.js`, "a file opened"); null: none */
  opened = computed(() => this.model.value.opened);
  /** the cell the person is at: the one chosen last, while the free canvas shows it (a docked one: its group); null: none */
  at = computed(() => {
    const id = this.docked.value.get(this.chosen.value) ?? this.chosen.value;
    return this.shownMode.value === "spatial" && this.model.value.cells.get(id)?.place.hidden === false ? id : null;
  });
  far = computed(() => this.shownMode.value === "spatial" && !this.plan.value.fullView && this.camera.value.z < FAR);
  empty = computed(() => this.shownMode.value !== "fit" && ![...this.model.value.cells.values()].some((c) => !c.place.hidden));

  #layoutShown = null;
  #beforeCol = null;
  #told = "";
  #listId = null;
  // the file or folder the agents list opened last and that is not shown yet ({key, id}), and all still opening
  #coming = null;
  #opening = new Set();
  #toastSeq = 0;
  // the point of the pane the zoom keeps in place (null: its centre), and the cell just made that is not here yet
  #zoomAt = null;
  #adding = null;
  // the views this page's `show` is on its way for, and the state reads on their way, each with what is newer than its
  // answer: the views shown since it was asked (`shown`: what is older than the `show` still says hidden, `#sent`) and
  // the canvas's events heard since (`news`, each with the view whose `show` was on its way then)
  #showing = new Map();
  #reads = new Set();
  // the views an opened file shows in One and nowhere else: for the canvas they stay hidden, so what is opened in One
  // leaves the free canvas and the columns as they are. To this page they show until the file is closed (`#ended`).
  // Each with what the canvas said of it last: hidden, or shown by another page or an agent meanwhile
  #inOne = new Map();

  constructor({ kernel, canvas, bus = null, storage = null, clock = globalThis, width = 1280, pane = { width: 1280, height: 800 }, lists = true, glides = () => false }) {
    super();
    this.lists = lists;
    this.glides = glides;
    this.kernel = kernel;
    this.canvas = canvas;
    this.bus = bus;
    this.storage = storage;
    this.clock = clock;
    this.mode = signal(readMode(storage, canvas));
    this.width = signal(width);
    this.pane = signal(pane);
    this.controls = frameControls((payload) => void this.#sent(payload));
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

  /** The canvas's `state` reply (raw): the model again, fit's pick and the docked kept. `news`: the events newer than it. */
  took(raw, news = []) {
    for (const c of Array.isArray(raw?.["cells"]) ? raw["cells"] : []) this.#said(c);
    for (const p of news) if (p["type"] === "frame") this.#said(p["cell"]);
    const s = stateOf(Array.isArray(raw?.["cells"]) ? { ...raw, cells: raw["cells"].map((c) => shownCell(c, this.#inOne)) } : raw, this.canvas);
    batch(() => {
      const m = modelOf(s, this.model.value.picked, this.model.value.docked, this.model.value.opened);
      this.model.value = news.reduce((was, p) => heard(was, p).model, m);
      if (this.model.value.opened === null) this.#ended();
      this.title.value = s.display_name;
      this.#showComing();
      this.#showAdded();
    });
  }

  /** One of the canvas's events. */
  heard(p) {
    const showing = p["type"] === "frame" && this.#showing.has(p["cell"]?.["id"]) ? p["cell"]["id"] : null;
    for (const read of this.#reads) read.news.push({ p, showing });
    if (p["type"] === "frame") this.#said(p["cell"]);
    const r = heard(this.model.value, p["type"] === "frame" ? { ...p, cell: shownCell(shownCell(p["cell"], this.#showing), this.#inOne) } : p);
    batch(() => {
      if (r.model !== this.model.value) this.model.value = r.model;
      if (r.model.opened === null) this.#ended();
      if (r.remount !== null) this.remount.value = { id: r.remount, n: (this.remount.value?.n ?? 0) + 1 };
      this.#showComing();
      this.#showAdded();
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

  /** The canvas's state again (the socket came back). What is heard until it is answered is newer than the answer. */
  reload() {
    const read = { shown: new Set(this.#showing.keys()), news: [] };
    this.#reads.add(read);
    void this.kernel.call(this.canvas, { type: "state" }).then((r) => {
      this.#reads.delete(read);
      if (this.disposed) return;
      try {
        const news = read.news.map(({ p, showing }) => (read.shown.has(showing) ? { ...p, cell: shownCell(p["cell"], read.shown) } : p));
        this.took(Array.isArray(r?.["cells"]) ? { ...r, cells: r["cells"].map((c) => shownCell(c, read.shown)) } : r, news);
      } catch (e) {
        this.toast(`✕ ${e.message}`);
      }
    });
  }

  // ─── the person's commands ───

  /** The agents list picked `id`: fit shows it. The person went elsewhere: a file opened is opened no more. */
  select(id) {
    this.#coming = null;
    this.#ended();
    this.model.value = { ...fitPicked(this.model.value, id, this.shownMode.value, this.narrow.value).model, opened: null };
    this.#goTo(id);
    // a guest picked under 768px opens as the column (#1288): the lists opened over it close, so it shows
    if (this.sideOpen.value && this.plan.value.fitId === id) this.sideOpen.value = false;
  }

  /** The lists' button under 768px (#1288): the lists open over the column, or close. */
  toggleSide() {
    this.sideOpen.value = this.narrow.value && !this.sideOpen.value;
  }

  /** The agents list of this page (not another tab's, `remote`) says how many questions are open (`asks {count}`). */
  listAsks(msg, remote) {
    if (!remote && msg?.type === "asks") this.asking.value = msg.count;
  }

  /** Delete `id`'s agent (Shift+✕, the head's menu): a locked one is said, not sent. */
  remove(id) {
    const r = deleted(this.model.value, id, this.shownMode.value, this.narrow.value);
    if ("refuse" in r) return this.toast(r.refuse);
    this.controls.delete(id);
    // a deleted guest: fit falls back to the first cell
    this.model.value = r.model;
  }

  /** The camera is the free canvas's alone: whether a press at a place (`onCell`: on a cell) moves it, and whether the
   *  wheel there zooms. Far away a cell is a card: nothing in it scrolls. */
  pans(onCell) {
    return this.shownMode.peek() === "spatial" && !onCell;
  }

  zooms(onCell) {
    return this.shownMode.peek() === "spatial" && (!onCell || this.far.peek());
  }

  /** The person is at cell `id` of the free canvas (a press on it, a pick); null: at none (a press beside the cells). */
  choose(id) {
    this.chosen.value = id;
  }

  /** The person added agent `id`: once its cell is here, the camera shows it and the person is at it. */
  added(id) {
    if (typeof id !== "string") return;
    this.#adding = id;
    this.#showAdded();
  }

  /** The view switch: a mode chosen is kept (storage) and drawn; the same mode again is no change. A canvas with no
   *  lists has no switch. */
  setMode(next) {
    if (!this.lists || !isMode(next) || next === this.mode.value) return;
    writeMode(this.storage, this.canvas, next);
    batch(() => {
      // another view of the canvas: a file opened is opened no more
      // (the view One alone shows leaves with it: One shows again what it showed before)
      const alone = this.#inOne.size > 0;
      this.#ended();
      if (this.model.value.opened !== null) this.model.value = alone ? closedOf(this.model.value) : { ...this.model.value, opened: null };
      this.mode.value = next;
    });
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

  /** A wheel turn over the empty canvas: the zoom the camera moves to, about the pane's point `at` (null: its centre). */
  wheel(deltaY, at = null) {
    this.glide.value = null;
    this.#zoomAt = at;
    this.zoomTarget.value = wheelZoom(this.zoomTarget.value, deltaY);
  }

  /** One animation step of the zoom about the wheel's point, else `centre` (pane px); true while it still moves. */
  zoomTick(centre) {
    const c = this.camera.value;
    const target = this.zoomTarget.value;
    if (c.z === target) return false;
    this.camera.value = { ...c, ...zoomAbout(c, this.#zoomAt ?? centre, zoomStep(c.z, target)) };
    return true;
  }

  /** The camera panned to (ox, oy). */
  panTo(ox, oy) {
    this.glide.value = null;
    this.camera.value = { ...this.camera.value, ox, oy };
  }

  /** The browser scrolled the pane by (x, y) to show a field of the cell the person is at: the free canvas's camera
   *  follows (`followed`); another view stands. */
  scrolled(x, y) {
    if (this.shownMode.peek() !== "spatial" || this.plan.peek().fullView) return;
    const { ox, oy } = followed(this.plan.peek().rects[this.at.peek()], this.pane.peek(), this.camera.peek(), x, y);
    this.panTo(ox, oy);
  }

  /** The camera at part `p` (0 to 1) of its way; at 1 it is there. */
  glideTick(p) {
    const g = this.glide.value;
    if (g === null) return;
    const on = (k) => g.from[k] + (g.to[k] - g.from[k]) * p;
    this.camera.value = p >= 1 ? { ...g.to } : { z: on("z"), ox: on("ox"), oy: on("oy") };
    if (p >= 1) this.glide.value = null;
  }

  /** A camera move the tree asks for (`moveToOf` / `viewOf`): fit picks, a full view maxes, else
   *  the camera goes as far as needed to show the rect and the person is at that cell. Returns the id to flash, or null. */
  reveal(r) {
    if (r.kind === "none") return null;
    if (r.kind === "pick") {
      this.select(r.id);
      return null;
    }
    if (r.show) this.controls.show(r.id);
    this.choose(r.id);
    if (r.kind === "full") {
      if (r.max) this.controls.max(r.id);
      return null;
    }
    if (this.#goTo(r.id)) return r.id;
    this.#cameraTo(revealed(r.rect, this.pane.value, this.camera.value));
    return r.id;
  }

  moveTo(id) {
    return this.reveal(moveToOf({ ...this.model.value, docked: this.docked.value }, this.shownMode.value, id, this.plan.value.rects));
  }

  view(id, focus) {
    return this.reveal(viewOf({ ...this.model.value, docked: this.docked.value }, this.shownMode.value, id, focus, this.plan.value.rects));
  }

  /** The agents list, or a chat's Open button, opens the file or folder `it`: the view of it this canvas has, else the
   *  one `make(it)` makes, is shown once its cell is here, unless the person picked something else meanwhile. Asked for
   *  again while it opens, it is the same one. A FILE is the opened file from then (#1374), with what the pane showed
   *  before it: `how` is {beside, among, line} (`beside`: opened from a chat, so it stands beside that chat where the pane
   *  is wide enough, and fit's pick stays the chat; `among`: the files of the card, for next and previous; `line`: the line its preview shows). Returns the
   *  id to flash, or null. */
  async open(it, make, how = {}) {
    const key = `${it.kind}:${it.path}`;
    this.#coming = { key, id: null, it, how };
    if (this.#opening.has(key)) return null;
    this.#opening.add(key);
    try {
      const had = await this.#viewOf(it);
      const id = had ?? (await make(it));
      if (this.#coming?.key !== key) return null;
      this.#coming.id = id;
      this.#coming.fresh = had === null;
      return this.#showComing();
    } finally {
      this.#opening.delete(key);
    }
  }

  /** A renderer asks to open a path (`ctx.page.open({path, dir?, among?, line?})`, #1374). A file opens beside the chat
   *  that asked (`open`), at `line` when it is text; a folder is shown in the page's file list: the agents list is told (`show_dir`), and under 768px
   *  the lists open over the column. On a canvas with no lists the folder opens as a cell. Returns the id to flash, or null. */
  async openPath(t, make) {
    const ask = pathAsk(t);
    if ("file" in ask) return this.open({ kind: "file", path: ask.file }, make, ask.how);
    if (!this.lists) return this.open({ kind: "dir", path: ask.dir }, make);
    if (this.#listId !== null && this.bus !== null) this.bus.post(SIDEBAR_TOPIC, { type: "show_dir", to: this.#listId, path: ask.dir });
    if (this.narrow.value) this.sideOpen.value = true;
    return null;
  }

  /** Another file of the opened file's card in its place (its preview's previous and next). */
  async openAmong(path, make) {
    const op = this.model.value.opened;
    if (op === null) return null;
    return this.open({ kind: "file", path }, make, { beside: op.beside, among: op.among });
  }

  /** THE VIEW A CARD'S SMALL PICTURES ARE READ THROUGH (#1374): the folder view of project folder `dir` this canvas
   *  has; else one is made from the presets (`presets()`) and hidden at once: it is there to read through, the person
   *  did not open it. A refusal is said to nobody: the card shows the name. Returns its id, or null. */
  async readerOf(dir, presets) {
    const had = await this.#viewOf({ kind: "dir", path: dir });
    if (had !== null) return had;
    const payload = readerMake((await presets())?.records, dir);
    if (payload === null) return null;
    const id = (await this.kernel.call(this.canvas, payload))?.["id"];
    if (typeof id !== "string") return null;
    this.controls.hide(id);
    return id;
  }

  /** Hide the cell `id` (its head's ✕ and menu). A file opened in One is closed; for the canvas it is hidden already,
   *  unless another page or an agent has shown it meanwhile. */
  hide(id) {
    const hidden = this.#inOne.get(id);
    if (hidden !== undefined) this.back();
    if (hidden !== true) this.controls.hide(id);
  }

  /** Back from the opened file (its preview's Back, the browser's own): the pane as it was before it, the camera too;
   *  the list selects what fit shows again. Under 768px the views it showed are hidden again. False: none is open. */
  back() {
    const op = this.model.value.opened;
    // the column view under 768px: the views shown for the file are hidden again, so the column is as it was
    const tidy = this.shownMode.value === "col" && this.narrow.value;
    const m = closedOf(this.model.value, tidy);
    if (m === null) return false;
    batch(() => {
      this.#coming = null;
      this.model.value = m;
      this.#ended();
      if (this.shownMode.value !== "fit" && !this.narrow.value) this.#cameraTo({ ...op.before.camera });
      if (tidy) for (const id of op.showed) this.controls.hide(id);
    });
    // a file opened from the list left the list's selection on its row: the list selects what is shown again
    if (!op.beside && op.before.picked !== null && this.#listId !== null && this.bus !== null) this.bus.post(SIDEBAR_TOPIC, { type: "restore", to: this.#listId, state: { selected: op.before.picked } });
    return true;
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
    for (const tell of this.#listWaits.splice(0)) tell(from);
  }

  // who waits for the agents list to say it is ready (`whenList`)
  #listWaits = [];

  /** The agents list's id, once it said it is ready (the page's file list). A chat drawn before the list is up asks
   *  about its paths then, not never (#1374); on a page with no list it stays unanswered. */
  whenList() {
    return this.#listId !== null ? Promise.resolve(this.#listId) : new Promise((tell) => this.#listWaits.push(tell));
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

  // One frame control, sent. A `show` holds against the news older than it (a `state` asked for before it, a `frame`
  // of a hide before it) until it is answered; a hide sent after it ends that.
  async #sent(payload) {
    const { type, id } = payload;
    if (type === "hide") {
      this.#showing.delete(id);
      for (const read of this.#reads) read.shown.delete(id);
    }
    if (type !== "show") return this.ask(payload);
    const mine = {};
    this.#showing.set(id, mine);
    for (const read of this.#reads) read.shown.add(id);
    try {
      const r = await this.ask(payload);
      // refused: nothing is shown, so every read says it as it is
      if (r === null) for (const read of this.#reads) read.shown.delete(id);
      return r;
    } finally {
      if (this.#showing.get(id) === mine) this.#showing.delete(id);
    }
  }

  async #viewOf(it) {
    for (const id of namedAs(this.model.value, it.path)) if (showsItem(await this.kernel.reflect(id, { tree: "none" }), it)) return id;
    return null;
  }

  #showComing() {
    const c = this.#coming;
    if (c === null || !this.model.value.cells.has(c.id)) return null;
    this.#coming = null;
    if (c.it.kind !== "file") return this.moveTo(c.id);
    return this.#showFile(c.id, c.it.path, { ...c.how, fresh: c.fresh === true });
  }

  // the view `id` of file `path` is here: it is the opened file. From a chat (`beside`) fit's pick stays the chat and
  // the plan puts the file beside it or in its place; from the list it is shown as before (fit picks it). Outside fit
  // the camera goes to it, except under 768px, where the plan draws it as the column.
  #showFile(id, path, how) {
    const before = { picked: this.model.value.picked, camera: { ...this.camera.value } };
    const fit = this.shownMode.value === "fit";
    let flash = null;
    batch(() => {
      // a hidden view is shown first: the opened file is a cell that shows
      const hidden = this.model.value.cells.get(id)?.place.hidden === true;
      how = { ...how, fresh: how.fresh === true || hidden };
      if (fit && how.fresh) {
        this.#inOne.set(id, true);
        if (!hidden) this.controls.hide(id);
      } else if (hidden) this.controls.show(id);
      const cells = new Map(this.model.value.cells);
      cells.set(id, { ...cells.get(id), place: { ...cells.get(id).place, hidden: false } });
      let m = openedOf({ ...this.model.value, cells }, id, path, how, before);
      if (fit && how.beside !== true) m = { ...fitPicked(m, id, "fit").model, opened: m.opened };
      this.model.value = m;
      if (!fit && !this.narrow.value) flash = this.moveTo(id);
      // under 768px the lists opened over the column close, so the file shows
      if (this.sideOpen.value) this.sideOpen.value = false;
    });
    return flash;
  }

  // the canvas's word on the raw cell `c`, when only One shows it here
  #said(c) {
    if (this.#inOne.has(c?.["id"])) this.#inOne.set(c["id"], c["place"]?.["hidden"] === true);
  }

  // the file opened in One is closed: the views only One showed are on this page too what they are on the canvas
  #ended() {
    if (this.#inOne.size === 0) return;
    const cells = new Map(this.model.value.cells);
    for (const [id, hidden] of this.#inOne) if (cells.has(id)) cells.set(id, { ...cells.get(id), place: { ...cells.get(id).place, hidden } });
    this.#inOne.clear();
    this.model.value = { ...this.model.value, cells };
  }

  // in the column view a pick scrolls to its column; false: another view is drawn
  #goTo(id) {
    if (this.shownMode.peek() !== "col") return false;
    this.toLeaf.value = { id: this.docked.peek().get(id) ?? id, n: (this.toLeaf.peek()?.n ?? 0) + 1 };
    return true;
  }

  // the cell the person added is here: it is shown, once
  #showAdded() {
    if (this.#adding === null || !this.model.value.cells.has(this.#adding)) return;
    const id = this.#adding;
    this.#adding = null;
    if (this.shownMode.value !== "fit") this.moveTo(id);
  }

  // the camera goes to `cam`: at once, or on its way there while the page glides
  #cameraTo(cam) {
    const from = this.camera.value;
    batch(() => {
      this.#zoomAt = null;
      this.zoomTarget.value = cam.z;
      if (from.z === cam.z && from.ox === cam.ox && from.oy === cam.oy) this.glide.value = null;
      else if (this.glides()) this.glide.value = { from, to: cam };
      else {
        this.glide.value = null;
        this.camera.value = cam;
      }
    });
  }

  #layoutTo(layout) {
    const cam = layoutCamera(this.#layoutShown, layout, { ...this.camera.value }, this.#beforeCol);
    this.#beforeCol = cam.before;
    this.#layoutShown = layout;
    batch(() => {
      this.glide.value = null;
      this.camera.value = cam.view;
      if (cam.zoom !== null) this.zoomTarget.value = cam.zoom;
    });
  }

  #tell(to = this.#listId) {
    if (to === null || this.bus === null) return;
    this.#listId = to;
    const plan = this.plan.value;
    const first = dockShown(plan, this.narrow.value, this.#told);
    const r = listTold(this.model.value, first ?? plan.fitId, first !== null || plan.mode === "fit", this.#told);
    this.#told = r.told;
    if (r.selected !== null) this.bus.post(SIDEBAR_TOPIC, { type: "restore", to, state: { selected: r.selected } });
  }
}
