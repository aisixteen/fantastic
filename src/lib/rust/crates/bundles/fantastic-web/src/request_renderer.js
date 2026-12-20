// The web host's renderer: the outbound allowlist, the credential ref per host and
// the recent requests. A plain ES module, mounted by the page into the frame body's shadow root.
// MVVM (#1100): `RequestVM` holds the host's last plain `reflect`; its `shown` is the
// allowlist, the credential per host and the recent requests; `render` draws them as text nodes
// only; the agent's `request_served` reads it again, never a timer.
import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

// pure
const WRITES = { GET: 1, HEAD: 1 };
export function isWrite(method) { return !WRITES[String(method).toUpperCase()]; }
export function statusClass(status) { return typeof status !== "number" ? "err" : status < 400 ? "ok" : "err"; }
export function clock(secs) {
  const d = new Date(secs * 1000), p = (n) => (n < 10 ? "0" : "") + n;
  return p(d.getHours()) + ":" + p(d.getMinutes()) + ":" + p(d.getSeconds());
}
export function credLabel(ref) { return typeof ref === "string" && ref !== "" ? ref : "none"; }

/** What the view shows of a reflect reply `r`: null when it is no reading (an error, a non-object). */
export function requestShape(r) {
  if (!r || typeof r !== "object" || r.error) return null;
  const allow = Array.isArray(r.request_allow) ? r.request_allow : [];
  const creds = r.request_credentials && typeof r.request_credentials === "object" ? r.request_credentials : {};
  const recent = Array.isArray(r.recent_requests) ? r.recent_requests : [];
  return {
    allow,
    creds: allow.map((host) => ({ host, label: credLabel(creds[host]) })),
    recent: recent.map((x) => ({
      method: String(x.method),
      write: isWrite(x.method),
      host: String(x.host),
      status: typeof x.status === "number" ? String(x.status) : "failed",
      statusClass: statusClass(x.status),
      at: clock(x.at),
    })),
  };
}

const CSS = `
*{box-sizing:border-box}
.view{padding:18px 24px;background:transparent;color:var(--fc-color-text-primary);font:14px/1.5 var(--fc-font-family-sans)}
h2{margin:18px 0 8px;font-size:12px;font-weight:600;letter-spacing:.04em;text-transform:uppercase;color:var(--fc-color-text-subtle)}
h2:first-child{margin-top:0}
.pills{display:flex;flex-wrap:wrap;gap:6px}
.pill{padding:2px 10px;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-well);font:12px/1.6 var(--fc-font-family-mono)}
.card{border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);box-shadow:var(--fc-shadow-bubble);padding:6px 12px}
.row{display:flex;gap:12px;align-items:baseline;padding:5px 0;border-bottom:1px solid var(--fc-color-line-faint)}
.row:last-child{border-bottom:0}
.k{flex:none;min-width:0;font:12px/1.6 var(--fc-font-family-mono);overflow-wrap:anywhere}
.v{margin-left:auto;text-align:right;color:var(--fc-color-text-muted);font:12px/1.6 var(--fc-font-family-mono);overflow-wrap:anywhere}
.m{flex:none;width:58px;font:600 12px/1.6 var(--fc-font-family-mono)}
.m.write{color:var(--fc-color-status-warn)}
.st{flex:none;width:36px;font:12px/1.6 var(--fc-font-family-mono)}
.st.ok{color:var(--fc-color-status-ok)}
.st.err{color:var(--fc-color-status-error)}
.empty{color:var(--fc-color-text-subtle)}
button{font:inherit;color:inherit;cursor:pointer;border:0;border-radius:var(--fc-radius-control);background:var(--fc-color-surface-button);padding:3px 10px;margin-top:14px}
button:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:2px}
`;

//   inputs     shown (the last good reading; a bad reply leaves the last one)
//   commands   read()
//   services   agent (ctx.agent: reflect, on), page (ctx.page: onReconnect)
export class RequestVM extends ViewModel {
  reading = signal(null);
  shown = computed(() => this.reading.value);
  #latest = 0;

  constructor({ agent, page = {} }) {
    super();
    this.agent = agent;
    // the agent publishes each request it serves: read again on that event
    this.own(
      agent.on((ev) => {
        if (ev && ev.type === "request_served") void this.read();
      }),
    );
    // the page's socket came back: what changed meanwhile is read
    if (typeof page.onReconnect === "function") this.own(page.onReconnect(() => void this.read()));
    void this.read();
  }

  /** The host's reflect again. Reads may overlap (an event, a click): only the newest lands. */
  read() {
    const mine = ++this.#latest;
    return this.agent.reflect().then(
      (r) => {
        const s = requestShape(r);
        if (mine === this.#latest && !this.disposed && s !== null) this.reading.value = s;
      },
      () => {},
    );
  }
}

/** The view: the three sections and the refresh button, drawn as text nodes. */
export function render(root, vm) {
  const el = (tag, cls, txt) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (txt !== undefined) e.textContent = txt;
    return e;
  };
  const box = (id, cls, kids) => {
    const e = el("div", cls);
    e.id = id;
    e.append(...kids);
    return e;
  };
  const row = (kids) => {
    const e = el("div", "row");
    e.append(...kids);
    return e;
  };
  // nothing is said until the first reading lands
  const loaded = vm.shown.value !== null;
  const empty = (txt) => (loaded ? [el("div", "empty", txt)] : []);
  const refresh = el("button", "", "Refresh");
  refresh.id = "refresh";
  refresh.type = "button";
  refresh.addEventListener("click", () => void vm.read());
  const s = vm.shown.value ?? { allow: [], creds: [], recent: [] };
  root.replaceChildren(
    el("h2", "", "Outbound hosts"),
    box("allow", "pills", s.allow.length === 0 ? (loaded ? [el("span", "empty", "no outbound host: request is off")] : []) : s.allow.map((h) => el("span", "pill", h))),
    el("h2", "", "Credential per host"),
    box("creds", "card", s.creds.length === 0 ? empty("none") : s.creds.map((c) => row([el("span", "k", c.host), el("span", "v", c.label)]))),
    el("h2", "", "Recent requests"),
    box(
      "recent",
      "card",
      s.recent.length === 0
        ? empty("none yet")
        : s.recent.map((x) =>
            row([el("span", "m" + (x.write ? " write" : ""), x.method), el("span", "k", x.host), el("span", "st " + x.statusClass, x.status), el("span", "v", x.at)]),
          ),
    ),
    refresh,
  );
}

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const root = document.createElement("div");
  ctx.body.appendChild(root);
  const vm = new RequestVM({ agent: ctx.agent, page: ctx.page });
  const off = view(root, vm, render);
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}
