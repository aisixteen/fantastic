import { ViewModel, signal, view } from "@fantastic/client/vm.js";

// THE SIDEBAR'S RENDERER (`sidebar.tools`, #871, #904): the page's left column, its children one under
// another (#1366). ONE served file (`export function mount(ctx)`). The sidebar's `reflect` (`ctx.reflect`)
// names its children, top to bottom, as `parts` (their ids, in the tree's child order, #920); each child's
// own renderer is mounted in a part of its own (`ctx.page.mount`). The last part takes the height the
// others leave. One control hides the column: hidden, it is a narrow strip that holds the control (the
// children's renderers stay mounted, only not drawn), so the page's canvas takes the width it frees.
// MVVM (#1100): `SidebarVM` holds whether it shows and how wide it is; `render` draws it.
// THE STATE (#1251): whether the person hid it is the page's model for the sidebar (`ctx.page.keep`,
// `{hidden}`), so a remount (the page drawn again) shows it as it was.
// THE WIDTH (#1364): its edge is dragged to make the column wider or narrower. The width is the browser's:
// it lives in `localStorage` under a key of the sidebar, as the canvas's view mode does, never in a record.
// UNDER 768px (#1288) the page draws it over the column, as wide as the page allows, not beside the
// canvas: it fills that box, and the page's own button opens and closes it.

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%}
.view{height:100%;margin:0;overflow:visible}
.col{position:relative;height:100%;width:var(--side-w,330px);max-width:calc(100vw - 448px);display:flex;flex-direction:column;min-height:0;padding:14px 0 12px 16px}
.col[hidden],.strip[hidden]{display:none}
.part{flex:none;min-width:0;min-height:0}
.part:not(.last){margin-right:44px}
.part.last{flex:1 1 0}
.strip{height:100%;width:44px;padding:17px 7px}
.edge{position:absolute;top:0;right:0;bottom:0;width:6px;z-index:1;cursor:col-resize;touch-action:none;user-select:none}
.edge:hover,.edge.on{background:var(--fc-color-line-selected)}
.tog{position:absolute;right:14px;top:17px;z-index:2;display:grid;place-items:center;width:30px;height:30px;padding:0;border:0;border-radius:var(--fc-radius-control);background:transparent;color:var(--fc-color-text-muted);cursor:pointer}
.strip .tog{position:static}
.tog svg{width:16px;height:16px;fill:none;stroke:currentColor;stroke-width:1.6;stroke-linecap:round;stroke-linejoin:round}
.tog:hover{background:var(--fc-color-surface-hover);color:var(--fc-color-text-primary)}
.tog:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:-2px}
@media (max-width:767px){
.col,.col[hidden]{display:flex;width:100%;max-width:none;padding:14px 0 12px 14px}
.part:not(.last){margin-right:14px}
.strip,.edge,.tog{display:none}
}
`;

// THE PARTS this renderer draws (`data-part`, #921): the control that hides and shows the column, and the
// slot each child's renderer is mounted in, with the child's `data-agent`. The edge dragged to resize the
// column is its own part.
var PARTS = ["show-hide", "slot", "side-edge"];

/** The least the column is dragged to, and what of the page it leaves to the rest: at 768px, the
 *  narrowest page that draws the column beside the canvas, it is 320px wide. */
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

//   inputs     kept (the page's model: `hidden`), store (the browser's, null: none), id (the sidebar's, the
//              store's key)
//   outputs    hidden, width (px; null: the default)
//   commands   toggle(), widen(w, page), widened()
//   services   none: the children's renderers are mounted by the view (`ctx.page.mount`)
export class SidebarVM extends ViewModel {
  hidden = signal(false);
  width = signal(null);

  #kept;
  #store;
  #id;

  constructor({ kept = { hidden: false }, store = null, id = "" } = {}) {
    super();
    this.#store = store;
    this.#id = id;
    this.width.value = readWidth(store, id);
    this.#kept = kept;
    this.hidden.value = kept.hidden;
  }

  /** Show the column if hidden, hide it if shown. The page's model keeps it for the next mount. */
  toggle() {
    this.hidden.value = !this.hidden.peek();
    this.#kept.hidden = this.hidden.peek();
  }

  /** The edge is dragged: the column `w` px wide, on a page `page` px wide. */
  widen(w, page) {
    this.width.value = widthAt(w, page);
  }

  /** The drag ended: the browser keeps the width. */
  widened() {
    var w = this.width.peek();
    if (w !== null) writeWidth(this.#store, this.#id, w);
  }
}

/** The control that hides the column and shows it again (calls `vm.toggle`): one button, in the column or in the strip. */
function togOf(vm) {
  var tog = document.createElement("button");
  tog.className = "tog";
  tog.setAttribute("type", "button");
  tog.setAttribute("data-part", "show-hide");
  tog.innerHTML = '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 4h14v12H3zM8 4v12"/></svg>';
  tog.addEventListener("click", function () { vm.toggle(); });
  return tog;
}

/** The slot child `id`'s renderer is mounted in; the last one takes the height the others leave. */
function slotOf(id, last) {
  var slot = document.createElement("div");
  slot.className = last ? "part last" : "part";
  slot.setAttribute("data-agent", id);
  slot.setAttribute("data-part", "slot");
  return slot;
}

/** The edge of the column `part`: a drag of it calls `vm.widen` from the width drawn, its end `vm.widened`. */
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

/** The view: the column `h.col` as wide as it was dragged, or the strip `h.strip`; the control `h.tog` stands in the one drawn. */
export function render(h, vm) {
  var hidden = vm.hidden.value, width = vm.width.value, tog = h.tog;
  // the control keeps the keyboard's focus when it moves: the same key shows the column again
  var root = h.col.getRootNode(), on = root.activeElement;
  if (width === null) h.col.style.removeProperty("--side-w");
  else h.col.style.setProperty("--side-w", width + "px");
  h.col.hidden = hidden;
  h.strip.hidden = !hidden;
  var home = hidden ? h.strip : h.col, label = (hidden ? "Show" : "Hide") + " the lists";
  if (tog.parentNode !== home) home.appendChild(tog);
  tog.setAttribute("aria-expanded", String(!hidden));
  tog.setAttribute("aria-label", label);
  tog.setAttribute("title", label);
  if (on && on !== root.activeElement) on.focus();
}

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = STYLE;
  ctx.root.appendChild(style);
  var col = document.createElement("div");
  col.className = "col";
  ctx.body.appendChild(col);
  var strip = document.createElement("div");
  strip.className = "strip";
  ctx.body.appendChild(strip);
  var kept = ctx.page.keep(function () { return { hidden: false }; });
  var store = null;
  try {
    store = localStorage;
  } catch (e) {
    /* a browser that keeps nothing */
  }
  var vm = new SidebarVM({ id: ctx.id, store: store, kept: kept });
  // the slots are built once: each child's renderer stays mounted in its own
  var parts = ctx.reflect && Array.isArray(ctx.reflect.parts) ? ctx.reflect.parts.map(String) : [];
  var offs = parts.map(function (id, i) {
    var slot = slotOf(id, i === parts.length - 1);
    col.appendChild(slot);
    return ctx.page.mount(id, slot);
  });
  col.appendChild(edgeOf(col, vm));
  var off = view({ col: col, strip: strip, tog: togOf(vm) }, vm, render);
  return function () {
    off();
    vm.dispose();
    offs.forEach(function (o) { if (typeof o === "function") o(); });
  };
}
