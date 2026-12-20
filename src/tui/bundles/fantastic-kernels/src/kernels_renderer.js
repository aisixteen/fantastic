import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

// THE KERNEL LIST'S RENDERER (`kernels.tools`, #871): the left rail of the sidebar — this kernel
// first (highlighted), then each connected kernel. ONE served file (`export function mount(ctx)`):
// its DOM lives in the frame's shadow root. MVVM (#1100): `KernelsVM` holds the list, its agent's
// (`ctx.reflect`, read again with the agent's `reflect`), read again when the agent says a kernel
// came or went (`tree_changed`); `render` draws it. It says to its host, on the page bus, topic
// `sidebar`: `select_kernel {guid}` (`from` is this agent).

var TOPIC = "sidebar";

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%}
.view{height:100%;margin:0;display:flex;flex-direction:column;min-height:0;overflow:hidden;background:transparent;color:var(--fc-color-text-primary);font:13px/1.45 var(--fc-font-family-sans)}
button{font:inherit;color:inherit;cursor:pointer;border:0;background:transparent;padding:0;text-align:left}
button:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:1px}
.hov:hover{background:var(--fc-color-surface-hover)}
.rail{flex:1 1 auto;width:64px;display:flex;flex-direction:column;align-items:center;gap:4px;padding:12px 0;border-right:1px solid var(--fc-color-line-button);overflow-y:auto;scrollbar-width:none}
.k{display:flex;flex-direction:column;align-items:center;gap:4px;width:58px;padding:6px 0 5px;border-radius:var(--fc-radius-card)}
.k .mark{position:relative;display:grid;place-items:center;width:34px;height:34px;border-radius:var(--fc-radius-card);font:600 11px/1 var(--fc-font-family-mono);text-transform:uppercase;background:var(--fc-color-surface-well);color:var(--fc-color-text-muted)}
.k.here .mark{background:var(--fc-color-accent-base);color:var(--fc-color-accent-on)}
.k .nm{max-width:56px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:11px;color:var(--fc-color-text-muted)}
.k.here .nm{color:var(--fc-color-text-primary);font-weight:600}
@media (max-width:520px) and (pointer:coarse){
.rail{position:absolute;top:6px;right:12px;max-width:110px;flex-direction:row;justify-content:flex-end;gap:6px;padding:0;border-right:0;overflow-x:auto;overflow-y:hidden}
.k{flex:none;width:auto;min-height:44px;padding:4px;border-radius:var(--fc-radius-panel);box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.k .nm{display:none}
.k .mark{width:30px;height:30px}
}
`;

export function shortGuid(g) { return String(g == null ? "" : g).slice(0, 6); }
export function markOf(name) {
  var words = String(name == null ? "" : name).split(/[^A-Za-z0-9]+/).filter(function (w) { return w !== ""; });
  if (words.length > 1) return words[0].charAt(0) + words[1].charAt(0);
  return (words[0] || "").slice(0, 2) || "?";
}
// the list as its agent holds it (its reflect's `kernels`): this kernel first {guid, name, here},
// then each connected kernel {guid, via}; a row with no guid is no kernel
export function kernelRows(list) {
  var rows = [];
  (Array.isArray(list) ? list : []).forEach(function (k) {
    if (!k || typeof k !== "object") return;
    if (k.here === true) { var n = String(k.name || "this kernel"); rows.unshift({ key: "here", guid: String(k.guid || ""), name: n, mark: markOf(n), here: true }); return; }
    if (typeof k.guid !== "string" || k.guid === "") return;
    var s = shortGuid(k.guid);
    rows.push({ key: k.guid, guid: k.guid, name: s, mark: markOf(s), here: false, via: String(k.via || "") });
  });
  return rows;
}

// THE PARTS this renderer draws (`data-part`, #921): the list, and a row per kernel keyed by
// its guid (`here` for this kernel).
var PARTS = ["kernels-list", "kernel:"];

//   inputs     kernels (its agent's `kernels`)
//   outputs    rows (`kernelRows`)
//   commands   read(), selectKernel(guid)
//   services   agent (ctx.agent: reflect, on), bus (ctx.bus: post), id, page (ctx.page: onReconnect)
export class KernelsVM extends ViewModel {
  kernels = signal([]);
  rows = computed(() => kernelRows(this.kernels.value));

  constructor({ agent, bus, id, kernels = [], page = {} }) {
    super();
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

  /** Say to the host to switch to the connected kernel `guid`. */
  selectKernel(guid) {
    try {
      this.bus.post(TOPIC, { from: this.id, type: "select_kernel", guid: guid });
    } catch (e) {}
  }
}

/** The view: the rail `strip` drawn from `vm.rows`; a connected kernel's click is `selectKernel`. */
export function render(strip, vm) {
  function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }
  strip.textContent = "";
  vm.rows.value.forEach(function (k) {
    var b = el("button", "k hov" + (k.here ? " here" : ""));
    b.type = "button"; b.dataset.part = "kernel:" + k.key; b.setAttribute("aria-label", k.here ? k.name : "Kernel " + k.name + (k.via ? " via " + k.via : ""));
    b.appendChild(el("span", "mark", k.mark)); b.appendChild(el("span", "nm", k.name));
    if (!k.here) b.addEventListener("click", function () { vm.selectKernel(k.guid); });
    strip.appendChild(b);
  });
}

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = (typeof ctx.page.skin === "string" ? ctx.page.skin + "\n" : "") + STYLE;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = '<nav class="rail" id="strip" data-part="kernels-list" aria-label="Kernels"></nav>';
  var vm = new KernelsVM({ agent: ctx.agent, bus: ctx.bus, id: ctx.id, kernels: ctx.reflect && ctx.reflect.kernels, page: ctx.page });
  var off = view(ctx.root.getElementById("strip"), vm, render);
  return function () { off(); vm.dispose(); };
}
