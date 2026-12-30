import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

// THE KERNEL LIST'S RENDERER (`kernels.tools`, #871), at the head of the sidebar: one line says which
// kernel this is, a press on it unfolds the connected ones (#1366). ONE served file
// (`export function mount(ctx)`): its DOM lives in the frame's shadow root. MVVM (#1100): `KernelsVM` holds
// the list, its agent's (`ctx.reflect`, read again with the agent's `reflect`), read again when the agent
// says a kernel came or went (`tree_changed`), and whether it is unfolded, kept over a remount
// (`ctx.page.keep`); `render` draws it. It says to its host, on the page bus, topic `sidebar`:
// `select_kernel {guid}` (`from` is this agent).

var TOPIC = "sidebar";

var STYLE = `
*{box-sizing:border-box}
:host{display:block}
.view{margin:0;background:transparent;color:var(--fc-color-text-primary);font:14px/1.45 var(--fc-font-family-sans)}
button{font:inherit;color:inherit;cursor:pointer;border:0;background:transparent;text-align:left}
button:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:-2px}
.k{display:flex;align-items:baseline;gap:8px;width:100%;min-height:36px;padding:7px 10px;border-radius:var(--fc-radius-card);overflow:hidden;white-space:nowrap}
button.k:hover{background:var(--fc-color-surface-hover)}
.k b{flex:0 1 auto;font-weight:650;overflow:hidden;text-overflow:ellipsis}
.k small{flex:1 1 0;min-width:0;font-size:.86em;color:var(--fc-color-text-muted);overflow:hidden;text-overflow:ellipsis}
.k svg{flex:none;align-self:center;width:14px;height:14px;fill:none;stroke:currentColor;stroke-width:1.6;stroke-linecap:round;stroke-linejoin:round;transition:rotate 200ms var(--fc-easing-standard)}
.k[aria-expanded="true"] svg{rotate:90deg}
@media (max-width:767px){.k{min-height:44px;padding-block:11px}}
@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
`;

export function shortGuid(g) { return String(g == null ? "" : g).slice(0, 6); }
// the list as its agent holds it (its reflect's `kernels`): this kernel first {guid, name, here},
// then each connected kernel {guid, via}; a row with no guid is no kernel
export function kernelRows(list) {
  var rows = [];
  (Array.isArray(list) ? list : []).forEach(function (k) {
    if (!k || typeof k !== "object") return;
    if (k.here === true) { var n = String(k.name || "this kernel"); rows.unshift({ key: "here", guid: String(k.guid || ""), name: n, here: true }); return; }
    if (typeof k.guid !== "string" || k.guid === "") return;
    var s = shortGuid(k.guid);
    rows.push({ key: k.guid, guid: k.guid, name: s, here: false, via: String(k.via || "") });
  });
  return rows;
}

// THE PARTS this renderer draws (`data-part`, #921): the list, and a row per kernel keyed by
// its guid (`here` for this kernel).
var PARTS = ["kernels-list", "kernel:"];

/** What the line of this kernel says beside its name: how many more there are. */
export function hereLine(others) { return "this computer" + (others > 0 ? ", " + others + " more" : ""); }

//   inputs     kernels (its agent's `kernels`), kept (the page's model: `open`)
//   outputs    rows (`kernelRows`), open (the connected ones are shown)
//   commands   read(), toggle(), selectKernel(guid)
//   services   agent (ctx.agent: reflect, on), bus (ctx.bus: post), id, page (ctx.page: onReconnect)
export class KernelsVM extends ViewModel {
  kernels = signal([]);
  rows = computed(() => kernelRows(this.kernels.value));
  open = signal(false);
  #kept;

  constructor({ agent, bus, id, kernels = [], page = {}, kept = { open: false } }) {
    super();
    this.#kept = kept;
    this.open.value = kept.open;
    this.agent = agent;
    this.bus = bus;
    this.id = id;
    this.kernels.value = Array.isArray(kernels) ? kernels : [];
    var off = agent.on((ev) => {
      if (ev && ev.type === "tree_changed") this.read();
    });
    if (typeof off === "function") this.own(off);
    // the page's socket came back: what changed meanwhile is read
    if (page && typeof page.onReconnect === "function") this.own(page.onReconnect(() => this.read()));
    this.read();
  }

  /** The agent's list again; a read with no list keeps the one it has. */
  read() {
    return Promise.resolve(this.agent.reflect()).then(
      (r) => {
        if (!this.disposed && r && typeof r === "object" && Array.isArray(r.kernels)) this.kernels.value = r.kernels;
      },
      function () {},
    );
  }

  /** Show the connected kernels, or only this one. */
  toggle() {
    this.open.value = !this.open.peek();
    this.#kept.open = this.open.peek();
  }

  /** Say to the host to switch to the connected kernel `guid`. */
  selectKernel(guid) {
    try {
      this.bus.post(TOPIC, { from: this.id, type: "select_kernel", guid: guid });
    } catch (e) {}
  }
}

/** The view: `strip` drawn from `vm`: this kernel's line, a button that unfolds the connected ones when there are any;
 *  a connected kernel's click is `selectKernel`. */
export function render(strip, vm) {
  function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }
  var rows = vm.rows.value, open = vm.open.value, others = rows.filter(function (k) { return !k.here; }).length;
  strip.textContent = "";
  rows.forEach(function (k) {
    if (!k.here && !open) return;
    var folds = k.here && others > 0;
    var b = el(k.here && !folds ? "div" : "button", "k" + (k.here ? " here" : ""));
    b.dataset.part = "kernel:" + k.key;
    b.appendChild(el("b", "", k.name));
    b.appendChild(el("small", "", k.here ? hereLine(others) : k.via ? "via " + k.via : ""));
    if (b.tagName === "BUTTON") b.type = "button";
    if (folds) {
      b.setAttribute("aria-expanded", String(open));
      b.insertAdjacentHTML("beforeend", '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8 5l5 5-5 5"/></svg>');
      b.addEventListener("click", function () { vm.toggle(); });
    } else if (!k.here) {
      b.setAttribute("aria-label", "Kernel " + k.name + (k.via ? " via " + k.via : ""));
      b.addEventListener("click", function () { vm.selectKernel(k.guid); });
    }
    strip.appendChild(b);
  });
}

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = (typeof ctx.page.skin === "string" ? ctx.page.skin + "\n" : "") + STYLE;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = '<nav id="strip" data-part="kernels-list" aria-label="Kernels"></nav>';
  var vm = new KernelsVM({ agent: ctx.agent, bus: ctx.bus, id: ctx.id, kernels: ctx.reflect && ctx.reflect.kernels, page: ctx.page, kept: ctx.page.keep(function () { return { open: false }; }) });
  var off = view(ctx.root.getElementById("strip"), vm, render);
  return function () { off(); vm.dispose(); };
}
