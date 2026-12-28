import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

// THE SIDEBAR'S RENDERER (`sidebar.tools`, #871, #904): the left column as a row of its children. ONE
// served file (`export function mount(ctx)`). The sidebar's `reflect` (`ctx.reflect`) names its
// children, left to right, as `parts` (their ids, in the tree's child order, #920); each
// child's own renderer is mounted in a part of its own (`ctx.page.mount`). Each part has its own
// show/hide control, in the part's title row: hidden, the part takes no width (its renderer stays
// mounted, only not drawn) and its control stands, small, at the left of the title row of the part
// next to it (#1366); with every part hidden one narrow strip holds the controls. The column is as wide
// as what is shown, so the page's canvas takes the width it frees. MVVM (#1100): `SidebarVM` holds which
// parts show and where each control stands; `render` draws it.
// THE STATE (#1251): which parts the person hid is the page's model for the sidebar
// (`ctx.page.keep`, `{hidden}`), so a remount (the page drawn again) shows the parts as they were.
// THE WIDTH (#1364): the edge of the last part, when it shows, is dragged to make the column wider or
// narrower. The width is the browser's: it lives in `localStorage` under a key of the sidebar, as the
// canvas's view mode does, never in a record.
// UNDER 768px (#1288) the page draws it over the column, as wide as the page allows, not beside the
// canvas: the row is as wide as the sidebar, and the last part, when shown, takes what the others leave.

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%}
.view{height:100%;margin:0;overflow:visible}
.row{height:100%;display:flex;flex-direction:row;min-height:0;width:max-content}
.part{flex:0 0 auto;min-width:0;min-height:0;height:100%;display:flex;flex-direction:column}
.part[data-line="true"]{border-right:1px solid var(--fc-color-line-button)}
.part:last-child{position:relative;width:var(--side-w,320px);max-width:calc(100vw - 448px)}
.part[data-open="false"],.row[hidden],.strip[hidden]{display:none}
.strip{height:100%;width:28px;display:flex;flex-direction:column}
.bar{flex:none;display:flex;min-width:0}
.edge{position:absolute;top:0;right:0;bottom:0;width:6px;z-index:1;cursor:col-resize;touch-action:none;user-select:none}
.edge:hover,.edge.on{background:var(--fc-color-line-selected)}
.tog{flex:1 1 auto;min-width:0;height:28px;display:flex;align-items:center;gap:6px;padding:0 8px;border:0;background:transparent;color:var(--fc-color-text-muted);font:600 11px/1 var(--fc-font-family-mono);text-transform:uppercase;letter-spacing:.5px;cursor:pointer;text-align:left}
.tog:hover{background:var(--fc-color-surface-hover)}
.tog:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:-2px}
.part .slot{flex:1 1 auto;min-height:0;min-width:0}
.tog[aria-expanded="false"]{flex:none;width:16px;padding:0;justify-content:center}
.tog[aria-expanded="false"] .nm{display:none}
.tog[aria-expanded="false"]~.tog[aria-expanded="true"]{padding:0}
.strip .tog[aria-expanded="false"]{width:28px}
@media (max-width:767px){
.row{width:100%}
.part:last-child:not([data-open="false"]){flex:1 1 0;width:auto;max-width:none}
.edge{display:none}
}
`;

// THE PARTS this renderer draws (`data-part`, #921): a child's show/hide control and the slot its
// renderer is mounted in, each with the child's `data-agent`; the wrapper around the slot is the child's
// `data-agent` alone, as `reflect` names it. A hidden child's control is in another child's wrapper. The edge
// dragged to resize the column is its own part.
var PARTS = ["show-hide", "slot", "side-edge"];

/** The least the last part is dragged to, and what of the page it leaves to the rest: at 768px, the
 *  narrowest page that draws the column beside the canvas, the part has its default 320px. */
export const MIN_WIDTH = 200;
export const REST = 448;

/** The width a drag to `w` gives on a page `page` px wide: whole pixels, within the bounds above. */
export function widthAt(w, page) {
  return Math.round(Math.max(MIN_WIDTH, Math.min(w, page - REST)));
}

/** The key the width of sidebar `id` is kept under. */
export function widthKey(id) { return "fantastic:sidebar:" + id + ":width"; }

/** The kept width: null when none was dragged, the store is absent or it holds nonsense. */
export function readWidth(store, id) {
  try {
    var w = Number(store.getItem(widthKey(id)));
    return Number.isInteger(w) && w >= MIN_WIDTH ? w : null;
  } catch (e) {
    return null;
  }
}

/** Keeps the width; a store that refuses (private mode, full) is the same as none. */
export function writeWidth(store, id, w) {
  try {
    store.setItem(widthKey(id), String(w));
  } catch (e) {
    /* the width lasts as long as the column is drawn */
  }
}

/** WHERE EACH PART'S CONTROL STANDS (`shown`: [{id, open}], in the parts' order). `rows`: per part the ids of the
 *  controls in its title row, left to right: those of the hidden parts next to it, then its own; none for a hidden
 *  part. A hidden part's control goes to the first shown part on its right, else to the last one on its left.
 *  `strip`: every control when no part is shown, else none. */
export function controlsOf(shown) {
  var rows = shown.map(function () { return []; });
  var waiting = [], last = -1;
  shown.forEach(function (p, i) {
    waiting.push(p.id);
    if (!p.open) return;
    rows[i] = waiting;
    waiting = [];
    last = i;
  });
  if (last < 0) return { rows: rows, strip: waiting };
  var own = rows[last].pop();
  rows[last] = rows[last].concat(waiting, own);
  return { rows: rows, strip: [] };
}

//   inputs     parts (the children `reflect` names), kept (the page's model: `hidden`, the parts the person hid),
//              store (the browser's, null: none), id (the sidebar's, the store's key)
//   outputs    shown ([{id, open}], in the parts' order), controls (`controlsOf`), width (the last part's, px; null: the default)
//   commands   toggle(id), widen(w, page), widened()
//   services   none: the children's renderers are mounted by the view (`ctx.page.mount`)
export class SidebarVM extends ViewModel {
  parts = signal([]);
  hidden = signal({});
  shown = computed(() => {
    var hidden = this.hidden.value;
    return this.parts.value.map(function (id) { return { id: id, open: !hidden[id] }; });
  });

  controls = computed(() => controlsOf(this.shown.value));

  width = signal(null);

  #kept;
  #store;
  #id;

  constructor({ parts = [], kept = { hidden: {} }, store = null, id = "" } = {}) {
    super();
    this.#store = store;
    this.#id = id;
    this.width.value = readWidth(store, id);
    this.parts.value = (Array.isArray(parts) ? parts : []).map(String);
    this.#kept = kept;
    this.hidden.value = Object.assign({}, kept.hidden);
  }

  /** Show the part `id` if hidden, hide it if shown; the others stay as they are. The page's model
   *  keeps it for the next mount. */
  toggle(id) {
    var next = Object.assign({}, this.hidden.peek());
    if (next[id]) delete next[id];
    else next[id] = true;
    this.hidden.value = next;
    this.#kept.hidden = next;
  }

  /** The edge is dragged: the last part `w` px wide, on a page `page` px wide. */
  widen(w, page) {
    this.width.value = widthAt(w, page);
  }

  /** The drag ended: the browser keeps the width. */
  widened() {
    var w = this.width.peek();
    if (w !== null) writeWidth(this.#store, this.#id, w);
  }
}

/** Child `id`'s show/hide control (calls `vm.toggle`): one button, which `render` puts where it stands. */
function togOf(id, vm) {
  var tog = document.createElement("button");
  tog.className = "tog";
  tog.setAttribute("type", "button");
  tog.setAttribute("data-agent", id);
  tog.setAttribute("data-part", "show-hide");
  var glyph = document.createElement("span");
  glyph.className = "gl";
  var nm = document.createElement("span");
  nm.className = "nm";
  nm.textContent = id;
  tog.appendChild(glyph);
  tog.appendChild(nm);
  tog.addEventListener("click", function () { vm.toggle(id); });
  return tog;
}

/** One part for child `id`: the wrapper, its title row and the slot its renderer is mounted in. */
function partOf(id) {
  var part = document.createElement("div");
  part.className = "part";
  part.setAttribute("data-agent", id);
  var bar = document.createElement("div");
  bar.className = "bar";
  var slot = document.createElement("div");
  slot.className = "slot";
  slot.setAttribute("data-agent", id);
  slot.setAttribute("data-part", "slot");
  part.appendChild(bar);
  part.appendChild(slot);
  return part;
}

/** The edge of `part`, the last one: a drag of it calls `vm.widen` from the width drawn, its end `vm.widened`. */
function edgeOf(part, vm) {
  var edge = document.createElement("div");
  edge.className = "edge";
  edge.setAttribute("data-part", "side-edge");
  edge.setAttribute("role", "separator");
  edge.setAttribute("aria-orientation", "vertical");
  edge.setAttribute("aria-label", "Sidebar width");
  var from = null;
  // no text is selected by the drag
  edge.addEventListener("mousedown", function (e) { e.preventDefault(); });
  edge.addEventListener("pointerdown", function (e) {
    if (e.button !== 0) return;
    edge.setPointerCapture(e.pointerId);
    edge.className = "edge on";
    from = { x: e.clientX, width: part.getBoundingClientRect().width };
  });
  edge.addEventListener("pointermove", function (e) {
    if (from !== null && e.clientX !== from.x) vm.widen(from.width + e.clientX - from.x, innerWidth);
  });
  var end = function () {
    if (from === null) return;
    from = null;
    edge.className = "edge";
    vm.widened();
  };
  edge.addEventListener("pointerup", end);
  edge.addEventListener("pointercancel", end);
  return edge;
}

/** The controls `ids` in `bar`, in that order; a bar that holds just them is left as it is. */
function fill(bar, ids, togs) {
  if (bar.children.length === ids.length && ids.every(function (id, i) { return bar.children[i] === togs[id]; })) return;
  ids.forEach(function (id) { bar.appendChild(togs[id]); });
}

/** The view: each part of `h.row` (one per child, in the parts' order) drawn or not, the last one as wide as it
 *  was dragged, and each control of `h.togs` (by its child's id) where it stands: a title row, or `h.strip`. */
export function render(h, vm) {
  var row = h.row, shown = vm.shown.value, controls = vm.controls.value;
  // a control that moves keeps the keyboard's focus: the same key shows the part again
  var root = row.getRootNode(), on = root.activeElement;
  var width = vm.width.value;
  if (width === null) row.style.removeProperty("--side-w");
  else row.style.setProperty("--side-w", width + "px");
  row.hidden = controls.strip.length > 0;
  h.strip.hidden = !row.hidden;
  shown.forEach(function (p, i) {
    var part = row.children[i], tog = h.togs[p.id], glyph = tog.children[0];
    part.setAttribute("data-open", p.open ? "true" : "false");
    // the line to the next shown part; the last one has none
    part.setAttribute("data-line", p.open && shown.slice(i + 1).some(function (q) { return q.open; }) ? "true" : "false");
    tog.setAttribute("aria-expanded", p.open ? "true" : "false");
    tog.setAttribute("aria-label", (p.open ? "Hide " : "Show ") + p.id);
    tog.setAttribute("title", (p.open ? "Hide " : "Show ") + p.id);
    glyph.textContent = p.open ? "‹" : "›";
    fill(part.children[0], controls.rows[i], h.togs);
  });
  fill(h.strip, controls.strip, h.togs);
  if (on && on !== root.activeElement) on.focus();
}

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = STYLE;
  ctx.root.appendChild(style);
  var row = document.createElement("div");
  row.className = "row";
  ctx.body.appendChild(row);
  var strip = document.createElement("div");
  strip.className = "strip";
  ctx.body.appendChild(strip);
  var kept = ctx.page.keep(function () { return { hidden: {} }; });
  var store = null;
  try {
    store = localStorage;
  } catch (e) {
    /* a browser that keeps nothing */
  }
  var vm = new SidebarVM({ id: ctx.id, store: store, parts: ctx.reflect && Array.isArray(ctx.reflect.parts) ? ctx.reflect.parts : [], kept: kept });
  // the parts are built once (each child's renderer stays mounted in its slot); the view draws which show
  var togs = {};
  var offs = vm.parts.value.map(function (id) {
    var part = partOf(id);
    togs[id] = togOf(id, vm);
    row.appendChild(part);
    return ctx.page.mount(id, part.children[1]);
  });
  var last = row.children[row.children.length - 1];
  if (last) last.appendChild(edgeOf(last, vm));
  var off = view({ row: row, strip: strip, togs: togs }, vm, render);
  return function () {
    off();
    vm.dispose();
    offs.forEach(function (o) { if (typeof o === "function") o(); });
  };
}
