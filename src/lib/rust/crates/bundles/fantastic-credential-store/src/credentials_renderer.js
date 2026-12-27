// credential_store's renderer (`export function mount(ctx)`): ref NAMES, hosts and field
// NAMES. NEVER A VALUE: it calls `list` (metadata only), never `get`; the model below keeps
// three whitelisted things per ref, so nothing else of a reply can reach a row.
// MVVM (#1100): `CredentialsVM` holds the last `list` reply and the rows drawn from it; the
// agent's published `stored` / `forgotten` read it again; `render` draws the rows as TEXT
// (never markup); ⟳ is the `read` command.
import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

const RO_CSS = `
.ro-view { padding: 10px 14px; height: 100%; overflow: auto; box-sizing: border-box;
  font: 12px/1.5 var(--fc-font-family-mono); color: var(--fc-color-text-cool); }
.ro-view .bar { display: flex; justify-content: flex-end; margin-bottom: 4px; }
.ro-view button { background: transparent; border: 1px solid color-mix(in srgb, var(--fc-color-accent-base) 40%, transparent); color: var(--fc-color-accent-base); border-radius: var(--fc-radius-control); font: inherit; cursor: pointer; padding: 0 6px; }
.ro-view .ctl { display: flex; gap: 6px; margin: 4px 0 8px; }
.ro-view input { flex: 1; background: color-mix(in srgb, var(--fc-color-shade) 30%, transparent); border: 1px solid color-mix(in srgb, var(--fc-color-accent-base) 35%, transparent); color: var(--fc-color-text-bright); font: inherit; padding: 3px 6px; border-radius: var(--fc-radius-control); }
.ro-view .head { margin: 10px 0 4px; font-size: 11px; letter-spacing: .1em; color: color-mix(in srgb, var(--fc-color-text-cool) 50%, transparent); }
.ro-view .line { color: var(--fc-color-text-bright); white-space: pre-wrap; word-break: break-word; }
.ro-view .dim { color: color-mix(in srgb, var(--fc-color-text-cool) 55%, transparent); white-space: pre-wrap; word-break: break-word; }
.ro-view .err { color: var(--fc-color-status-error); white-space: pre-wrap; }
`;

const asDict = (v) => (v !== null && typeof v === "object" && !Array.isArray(v) ? v : null);
const asList = (v) => (Array.isArray(v) ? v : []);
const str = (v, k) => {
  const d = asDict(v);
  const x = d === null ? undefined : d[k];
  return typeof x === "string" ? x : "";
};
const head = (text) => ({ kind: "head", text });
const line = (text, depth = 0) => ({ kind: "line", text, depth });
const dim = (text, depth = 0) => ({ kind: "dim", text, depth });
const err = (text) => ({ kind: "err", text });

/** The text of a refusal reply (`{error}`), or null. */
export function refusalOf(reply) {
  const d = asDict(reply);
  if (d === null || d.error === undefined || d.error === null) return null;
  const e = typeof d.error === "string" ? d.error : JSON.stringify(d.error);
  return typeof d.message === "string" ? `${e}: ${d.message}` : e;
}

// THE MODEL
/** Names only: a list keeps its strings; an object keeps its KEYS. */
function fieldNames(v) {
  if (Array.isArray(v)) return v.filter((x) => typeof x === "string");
  const d = asDict(v);
  return d === null ? [] : Object.keys(d);
}

export function credentialsState(reply) {
  const d = asDict(reply);
  const refs = asList(d?.refs).map((r) => ({
    name: str(r, "ref"),
    host: str(r, "host") || null,
    fields: fieldNames(asDict(r)?.fields),
  }));
  return { refs, loaded: d !== null && Array.isArray(d.refs), refusal: refusalOf(reply) };
}

export function credentialRows(s) {
  const out = [];
  if (s.refusal !== null) out.push(err(`refused: ${s.refusal}`));
  out.push(head("REFS"));
  if (s.loaded && s.refs.length === 0) out.push(dim("no refs", 1));
  for (const r of s.refs) {
    out.push(line(`${r.name}  host ${r.host ?? "-"}`, 1));
    out.push(dim(`fields: ${r.fields.join(", ")}`, 2));
  }
  return out;
}

/** What the agent publishes when a ref is stored or forgotten: the store names the ref, never a value. */
const EVENTS = new Set(["stored", "forgotten"]);

//   inputs     reply (the last `list` reply)
//   outputs    rows (`credentialRows` of `credentialsState`)
//   commands   read()
//   services   agent (ctx.agent: call, on), page (ctx.page: onReconnect)
export class CredentialsVM extends ViewModel {
  reply = signal(undefined);
  rows = computed(() => (this.reply.value === undefined ? [] : credentialRows(credentialsState(this.reply.value))));
  #latest = 0;

  constructor({ agent, page = {} }) {
    super();
    this.agent = agent;
    this.own(
      agent.on((ev) => {
        if (EVENTS.has(String(asDict(ev)?.type))) void this.read();
      }),
    );
    // the page's socket came back: what changed meanwhile is read
    if (typeof page.onReconnect === "function") this.own(page.onReconnect(() => void this.read()));
    void this.read();
  }

  /** `list` again. Reads may overlap (an event, a click): only the newest lands. */
  read() {
    const mine = ++this.#latest;
    return this.agent
      .call({ type: "list" })
      .catch((e) => ({ error: String(e && e.message ? e.message : e) }))
      .then((got) => {
        if (mine === this.#latest && !this.disposed) this.reply.value = got;
      });
  }
}

/** The view: each row as a text div of its kind, indented by its depth. */
export function render(body, vm) {
  body.replaceChildren();
  for (const r of vm.rows.value) {
    const e = document.createElement("div");
    e.className = r.kind;
    e.textContent = `${"  ".repeat(r.depth ?? 0)}${r.text}`;
    body.appendChild(e);
  }
}

export function mount(ctx) {
  const el = (tag, cls, t = "") => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (t) e.textContent = t;
    return e;
  };
  const style = el("style");
  style.textContent = RO_CSS;
  ctx.root.appendChild(style);
  const root = el("div", "ro-view credentials");
  ctx.body.appendChild(root);
  const bar = el("div", "bar");
  const again = el("button", "refresh", "⟳ refresh");
  again.title = "read it again";
  bar.appendChild(again);
  const body = el("div", "body");
  root.append(bar, el("div", "ctl"), body);
  const vm = new CredentialsVM({ agent: ctx.agent, page: ctx.page });
  again.addEventListener("click", () => void vm.read());
  const off = view(body, vm, render);
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}
