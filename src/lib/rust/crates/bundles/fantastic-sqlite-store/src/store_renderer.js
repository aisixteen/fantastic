// sqlite_store's renderer (`export function mount(ctx)`): the SQLite files its
// `query` may read, as (file, size) rows. It reads the store's `reflect`
// (`agent.reflect`, the kernel's own read) and reads again on the store's
// published writes.
// MVVM (#1100): `SqliteStoreVM` holds the last reflect reply and the files shown from it;
// `render` draws them as TEXT; a published write reads it again (one read at a time).
import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

const CSS = `
.view{padding:16px 24px;color:var(--fc-color-text-primary);font:14px/1.5 var(--fc-font-family-sans);box-sizing:border-box;height:100%;overflow:auto}
.view *{box-sizing:border-box}
h1{margin:0 0 4px;font-size:18px;font-weight:600;letter-spacing:-.01em}
.sub{margin:0 0 14px;color:var(--fc-color-text-subtle);font:12px var(--fc-font-family-mono)}
table{width:100%;border-collapse:collapse;background:var(--fc-color-surface-raised);border-radius:var(--fc-radius-card);box-shadow:var(--fc-shadow-bubble)}
th,td{text-align:left;padding:8px 12px;border-bottom:1px solid var(--fc-color-line-faint)}
th{font-size:11px;font-weight:600;color:var(--fc-color-text-muted)}
td.file{font:12px var(--fc-font-family-mono);word-break:break-all}
td.size{text-align:right;color:var(--fc-color-text-subtle);white-space:nowrap}
.empty,.err{color:var(--fc-color-text-subtle)}
.err{color:var(--fc-color-status-error)}
`;

/** The store's published writes: a closed list (the file grew, shrank or was replaced). */
const WRITES = { appended: 1, pruned: 1, injected: 1, bytes_put: 1 };

/** A byte count as text. */
export const size = (n) => (typeof n !== "number" ? "missing" : n < 1024 ? n + " B" : n < 1048576 ? (n / 1024).toFixed(1) + " KB" : (n / 1048576).toFixed(1) + " MB");

/** What the view shows of a reflect reply `r` of store `id`: {error}, or its allowed files. */
export function filesShape(r, id) {
  if (!r || typeof r !== "object" || typeof r.error === "string") return { error: true };
  const rows = Array.isArray(r.query_allow) ? r.query_allow : [];
  return {
    sub: id + " · " + rows.length + " file" + (rows.length === 1 ? "" : "s"),
    files: rows.map((x) => ({ file: String(x.file), size: size(x.size) })),
  };
}

//   inputs     reply (the last reflect, or null when the read failed; undefined before the first)
//   outputs    shown (`filesShape`)
//   commands   read()
//   services   agent (ctx.agent: reflect, on), id, page (ctx.page: onReconnect)
export class SqliteStoreVM extends ViewModel {
  reply = signal(undefined);
  shown = computed(() => (this.reply.value === undefined ? null : filesShape(this.reply.value, this.id)));
  #reading = false;
  #again = false;

  constructor({ agent, id, page = {} }) {
    super();
    this.agent = agent;
    this.id = id;
    this.own(
      agent.on((ev) => {
        if (ev && typeof ev === "object" && typeof ev.error !== "string" && WRITES[ev.type] === 1) void this.read();
      }),
    );
    // the page's socket came back: what changed meanwhile is read
    if (typeof page.onReconnect === "function") this.own(page.onReconnect(() => void this.read()));
    void this.read();
  }

  /** The store's reflect again. One read at a time: events heard while one runs ask for one more after it. */
  read() {
    if (this.#reading) {
      this.#again = true;
      return Promise.resolve();
    }
    this.#reading = true;
    const done = () => {
      this.#reading = false;
      if (this.#again && !this.disposed) {
        this.#again = false;
        return this.read();
      }
    };
    return this.agent.reflect().then(
      (r) => this.#took(r),
      () => this.#took(null),
    ).then(done);
  }

  #took(r) {
    if (!this.disposed) this.reply.value = r;
  }
}

/** The view: the title, the count line, then the table (or why there is none). */
export function render(root, vm) {
  const el = (tag, cls, txt) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (txt !== undefined) e.textContent = txt;
    return e;
  };
  const sub = el("p", "sub");
  sub.id = "sub";
  const out = el("div");
  out.id = "out";
  root.replaceChildren(el("h1", "", "SQLite files this store may query"), sub, out);
  const s = vm.shown.value;
  if (s === null) return;
  if (s.error) {
    out.appendChild(el("p", "err", "Could not read the store."));
    return;
  }
  sub.textContent = s.sub;
  if (!s.files.length) {
    out.appendChild(el("p", "empty", "No file is allowed: query_allow is empty."));
    return;
  }
  const t = el("table");
  const h = el("tr");
  h.append(el("th", "", "File"), el("th", "", "Size"));
  t.appendChild(h);
  for (const x of s.files) {
    const tr = el("tr");
    tr.append(el("td", "file", x.file), el("td", "size", x.size));
    t.appendChild(tr);
  }
  out.appendChild(t);
}

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const root = document.createElement("div");
  ctx.body.appendChild(root);
  const vm = new SqliteStoreVM({ agent: ctx.agent, id: ctx.id, page: ctx.page });
  const off = view(root, vm, render);
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}
