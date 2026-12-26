import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

// THE SIDEBAR'S RENDERER (`sidebar.tools`, #871, #904): the left column as a row of its children. ONE
// served file (`export function mount(ctx)`). The sidebar's `reflect` (`ctx.reflect`) names its
// children, left to right, as `parts` (their ids, in the tree's child order, #920); each
// child's own renderer is mounted in a part of its own (`ctx.page.mount`). Each part has its own
// show/hide control: hidden, it is a narrow strip with the control alone (its renderer stays
// mounted, only not drawn), and the column is as wide as what is shown, so the page's canvas takes
// the width it frees. MVVM (#1100): `SidebarVM` holds which parts show; `render` draws it.
// THE STATE (#1251): which parts the person hid is the page's model for the sidebar
// (`ctx.page.keep`, `{hidden}`), so a remount (the page drawn again) shows the parts as they were.
// THE WIDTH (#1364): the edge of the last part, when it shows, is dragged to make the column wider or
// narrower. The width is the browser's: it lives in `localStorage` under a key of the sidebar, as the
// canvas's view mode does, never in a record.
// UNDER 768px (#1288) the page draws it over the column, as wide as the page allows, not beside the
// canvas: the row is as wide as the sidebar, and the last part, when shown, takes what the others leave
// (a hidden one keeps its narrow strip).

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%}
.view{height:100%;margin:0;overflow:visible}
.row{height:100%;display:flex;flex-direction:row;min-height:0;width:max-content}
.part{flex:0 0 auto;min-width:0;min-height:0;height:100%;display:flex;flex-direction:column;border-right:1px solid var(--fc-color-line-button)}
.part:last-child{position:relative;width:var(--side-w,320px);max-width:calc(100vw - 448px);border-right:0}
.edge{position:absolute;top:0;right:0;bottom:0;width:6px;z-index:1;cursor:col-resize;touch-action:none;user-select:none}
.edge:hover,.edge.on{background:var(--fc-color-line-selected)}
.part .tog{flex:none;height:28px;display:flex;align-items:center;gap:6px;padding:0 8px;border:0;background:transparent;color:var(--fc-color-text-muted);font:600 11px/1 var(--fc-font-family-mono);text-transform:uppercase;letter-spacing:.5px;cursor:pointer;text-align:left}
.part .tog:hover{background:var(--fc-color-surface-hover)}
.part .tog:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:-2px}
.part .slot{flex:1 1 auto;min-height:0;min-width:0}
.part[data-open="false"]{width:28px}
.part[data-open="false"] .slot,.part[data-open="false"] .edge{display:none}
.part[data-open="false"] .tog{padding:0;justify-content:center}
.part[data-open="false"] .tog .nm{display:none}
@media (max-width:767px){
.row{width:100%}
.part:last-child:not([data-open="false"]){flex:1 1 0;width:auto;max-width:none}
.edge{display:none}
}
`;

// THE PARTS this renderer draws (`data-part`, #921): a child's show/hide control and the slot its
// renderer is mounted in, each with the child's `data-agent`; the wrapper around them is the child's
// `data-agent` alone, as `reflect` names it. The edge dragged to resize the column is its own part.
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

//   inputs     parts (the children `reflect` names), kept (the page's model: `hidden`, the parts the person hid),
//              store (the browser's, null: none), id (the sidebar's, the store's key)
//   outputs    shown ([{id, open}], in the parts' order), width (the last part's, px; null: the default)
//   commands   toggle(id), widen(w, page), widened()
//   services   none: the children's renderers are mounted by the view (`ctx.page.mount`)
export class SidebarVM extends ViewModel {
  parts = signal([]);
  hidden = signal({});
  shown = computed(() => {
    var hidden = this.hidden.value;
    return this.parts.value.map(function (id) { return { id: id, open: !hidden[id] }; });
  });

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

/** One part for child `id`: the wrapper, its show/hide control (calls `vm.toggle`) and the slot its
 *  renderer is mounted in. */
function partOf(id, vm) {
  var part = document.createElement("div");
  part.className = "part";
  part.setAttribute("data-agent", id);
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
  var slot = document.createElement("div");
  slot.className = "slot";
  slot.setAttribute("data-agent", id);
  slot.setAttribute("data-part", "slot");
  part.appendChild(tog);
  part.appendChild(slot);
  tog.addEventListener("click", function () { vm.toggle(id); });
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

/** The view: each part of `row` (one per child, in the parts' order) drawn open or hidden, the last one as
 *  wide as it was dragged. */
export function render(row, vm) {
  var width = vm.width.value;
  if (width === null) row.style.removeProperty("--side-w");
  else row.style.setProperty("--side-w", width + "px");
  vm.shown.value.forEach(function (p, i) {
    var part = row.children[i];
    if (!part) return;
    var tog = part.children[0], glyph = tog.children[0];
    part.setAttribute("data-open", p.open ? "true" : "false");
    tog.setAttribute("aria-expanded", p.open ? "true" : "false");
    tog.setAttribute("aria-label", (p.open ? "Hide " : "Show ") + p.id);
    tog.setAttribute("title", (p.open ? "Hide " : "Show ") + p.id);
    glyph.textContent = p.open ? "‹" : "›";
  });
}

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = STYLE;
  ctx.root.appendChild(style);
  var row = document.createElement("div");
  row.className = "row";
  ctx.body.appendChild(row);
  var kept = ctx.page.keep(function () { return { hidden: {} }; });
  var store = null;
  try {
    store = localStorage;
  } catch (e) {
    /* a browser that keeps nothing */
  }
  var vm = new SidebarVM({ id: ctx.id, store: store, parts: ctx.reflect && Array.isArray(ctx.reflect.parts) ? ctx.reflect.parts : [], kept: kept });
  // the parts are built once (each child's renderer stays mounted in its slot); the view draws which show
  var offs = vm.parts.value.map(function (id) {
    var part = partOf(id, vm);
    row.appendChild(part);
    return ctx.page.mount(id, part.children[1]);
  });
  var last = row.children[row.children.length - 1];
  if (last) last.appendChild(edgeOf(last, vm));
  var off = view(row, vm, render);
  return function () {
    off();
    vm.dispose();
    offs.forEach(function (o) { if (typeof o === "function") o(); });
  };
}
