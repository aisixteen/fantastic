// The home's renderer (`user_store.tools`, `export function mount(ctx)`): this
// fantastic's folder switch and name, the stored locations, the keys (refs and hosts,
// never values) and the saved set-ups. It calls its own `list` only (the page holds
// no writer).
// MVVM (#1100): `HomeVM` holds the last `list` reply (the reflect only; the agent publishes
// no events) and the refusal text of the last call; `render` draws the parts by their ids.
import { ViewModel, batch, computed, signal, view } from "@fantastic/client/vm.js";

const CSS = `
  .view { padding: 14px 16px; font: 13px/1.45 var(--fc-font-family-sans); color: var(--fc-color-text-primary); box-sizing: border-box; height: 100%; overflow: auto; }
  h2 { margin: 14px 0 6px; font: 600 11px var(--fc-font-family-mono); letter-spacing: .6px; text-transform: uppercase; color: var(--fc-color-text-muted); }
  h2:first-child { margin-top: 0; }
  .row { display: flex; align-items: center; gap: 8px; padding: 5px 0; border-bottom: 1px solid var(--fc-color-line-faint); min-width: 0; }
  .grow { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dim { color: var(--fc-color-text-subtle); font-size: 11px; }
  code { font: 12px var(--fc-font-family-mono); }
  button { font: inherit; font-size: 12px; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 3px 10px; cursor: pointer; }
  button:hover { background: var(--fc-color-surface-hover); border-color: var(--fc-color-line-strong); }
  button.x { padding: 1px 8px; }
  .here { color: var(--fc-color-status-ok); font-size: 11px; }
  .empty { color: var(--fc-color-text-faint); padding: 4px 0; }
  .err { color: var(--fc-color-status-error); }
  label.sw { display: flex; align-items: center; gap: 6px; cursor: pointer; white-space: nowrap; }
  label.sw input { margin: 0; accent-color: var(--fc-color-accent-base); }
  input.name { flex: 1 1 auto; min-width: 0; font: 12px var(--fc-font-family-mono); color: inherit; background: var(--fc-color-surface-field); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 3px 7px; }
  a { color: var(--fc-color-accent-base); }
`;

const BODY = `
<h2>This fantastic</h2>
<div id="here" class="row"></div>
<div id="name" class="dim"></div>
<div id="folder" class="dim"></div>
<h2>Stored locations</h2>
<div id="locs"></div>
<h2>Keys</h2>
<div id="keys"></div>
<h2>AI set-ups</h2>
<div id="tpls"></div>
<div id="home" class="dim" style="margin-top:12px"></div>
<div id="err" class="err"></div>
`;

export const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

/** "just now", "5 min ago", ... of `t` (seconds) at `now` (seconds). */
export const ago = (t, now) => {
  if (!t) return "";
  const s = Math.max(0, now - t);
  return s < 90 ? "just now" : s < 5400 ? `${Math.round(s / 60)} min ago` : s < 129600 ? `${Math.round(s / 3600)} h ago` : `${Math.round(s / 86400)} d ago`;
};

/** The home's parts as HTML (every value escaped), from a `list` reply `r` at `now` (seconds). */
export function homeShape(r, now) {
  const none = (t) => `<div class="empty">${t}</div>`;
  return {
    here:
      `<span class="grow"><code>${esc(r.here.path)}</code></span>` +
      `<span class="dim">${r.here.register_home_folder ? "registered in home" : "not registered in home"}</span>`,
    name: r.here.name || r.here.guid || "",
    folder: r.here.stored ? `folder: fantastics/${r.here.folder}` : "not registered",
    locs:
      r.locations.length === 0
        ? none("none stored")
        : r.locations
            .map(
              (l) =>
                `<div class="row"><span class="grow"><b>${esc(l.folder)}</b> ${l.here ? '<span class="here">· this one</span>' : ""}<br><code class="dim">${esc(l.path)}</code>${l.exists ? "" : ' <span class="err">· gone</span>'}` +
                `${l.canvas ? `<br><a href="${esc(l.canvas)}" target="_blank" rel="noopener">canvas</a>` : ""}</span>` +
                `<span class="dim">${esc(ago(l.last_seen, now))}</span></div>`,
            )
            .join(""),
    keys:
      r.keys.length === 0
        ? none("none stored")
        : r.keys.map((k) => `<div class="row"><code class="grow">${esc(k.ref)}</code><span class="dim">${esc(k.host)} · ${esc(k.store)}</span></div>`).join(""),
    tpls: r.saved.length === 0 ? none("none saved") : r.saved.map((t) => `<div class="row"><code class="grow">${esc(t)}</code></div>`).join(""),
    home: `kept in ${r.home}`,
  };
}

//   inputs     reply (the last `list` reply, without its refusal), error (the last call's refusal text), now (seconds)
//   outputs    shown (`homeShape`, or null before the first reply)
//   commands   read()
//   services   agent (ctx.agent: call), clock (now() in ms)
export class HomeVM extends ViewModel {
  reply = signal(null);
  error = signal("");
  now = signal(0);
  shown = computed(() => (this.reply.value === null ? null : homeShape(this.reply.value, this.now.value)));

  constructor({ agent, clock = Date }) {
    super();
    this.agent = agent;
    this.clock = clock;
    void this.read();
  }

  /** `list` again. */
  read() {
    return this.agent.call({ type: "list" }).then((r) => {
      if (this.disposed) return;
      batch(() => {
        this.error.value = r && r.error ? r.error : "";
        if (r && !r.error) {
          this.now.value = this.clock.now() / 1000;
          this.reply.value = r;
        }
      });
    });
  }
}

/** The view: the parts by their ids (the body's markup is fixed; only their content changes). */
export function render(root, vm) {
  const $ = (id) => root.querySelector(`#${id}`);
  $("err").textContent = vm.error.value;
  const s = vm.shown.value;
  if (s === null) return;
  $("here").innerHTML = s.here;
  $("name").textContent = s.name;
  $("folder").textContent = s.folder;
  $("locs").innerHTML = s.locs;
  $("keys").innerHTML = s.keys;
  $("tpls").innerHTML = s.tpls;
  $("home").textContent = s.home;
}

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = BODY;
  // typing is typing: no canvas shortcut may take a key
  const stop = (e) => e.stopPropagation();
  ctx.body.addEventListener("keydown", stop);
  const vm = new HomeVM({ agent: ctx.agent });
  const off = view(ctx.body, vm, render);
  return () => {
    off();
    vm.dispose();
    ctx.body.removeEventListener("keydown", stop);
    style.remove();
  };
}
