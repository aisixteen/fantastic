// ram_store's renderer (`export function mount(ctx)`): owners, row and fold counts, and a
// search box over the caller's own text index. Counts only: no row body is drawn. It reads by
// its own verbs (`dump`, `search`) and reads again on the store's published writes.
// MVVM (#1100): `StoreVM` holds the last `dump` reply and the last search; its rows are drawn
// as TEXT; ⟳ is the `read` command, the box is the `search` command.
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
const num = (v, k) => {
  const d = asDict(v);
  const x = d === null ? undefined : d[k];
  return typeof x === "number" && Number.isFinite(x) ? x : null;
};
const head = (text) => ({ kind: "head", text });
const line = (text, depth = 0) => ({ kind: "line", text, depth });
const dim = (text, depth = 0) => ({ kind: "dim", text, depth });
const err = (text) => ({ kind: "err", text });

/** The text of a refusal reply (`{error}`), or null. */
function refusalOf(reply) {
  const d = asDict(reply);
  if (d === null || d.error === undefined || d.error === null) return null;
  const e = typeof d.error === "string" ? d.error : JSON.stringify(d.error);
  return typeof d.message === "string" ? `${e}: ${d.message}` : e;
}

// THE MODEL: a dump → owners with two numbers; a search → its hits
export function storeState(reply) {
  const s = { owners: {}, total: 0, dumpError: refusalOf(reply), loaded: false };
  const d = asDict(reply);
  if (s.dumpError !== null || d === null) return s;
  const tables = asDict(d.tables);
  const rows = asList(tables?.rows);
  for (const r of rows) (s.owners[str(r, "owner")] ??= { rows: 0, folds: 0 }).rows++;
  for (const f of asList(tables?.fold_refs)) (s.owners[str(f, "owner")] ??= { rows: 0, folds: 0 }).folds++;
  s.total = rows.length;
  s.loaded = true;
  return s;
}

export function hitsState(query, reply) {
  const matches = asList(asDict(reply)?.matches).map((m) => ({ id: num(m, "id") ?? 0, line: num(m, "line") ?? 0, text: str(m, "text") }));
  return {
    query,
    matches,
    total: num(reply, "total") ?? matches.length,
    truncated: asDict(reply)?.truncated === true,
    error: refusalOf(reply),
  };
}

export function storeRows(s, hits) {
  const out = [];
  if (s.dumpError !== null) out.push(err(`owners not readable: ${s.dumpError}`));
  else if (!s.loaded) out.push(dim("reading…", 1));
  else {
    const names = Object.keys(s.owners).sort();
    out.push(head(`OWNERS · ${names.length} · ${s.total} rows`));
    if (names.length === 0) out.push(dim("no rows yet", 1));
    for (const o of names) out.push(line(`${o}  ${s.owners[o].rows} rows  ${s.owners[o].folds} folds`, 1));
  }
  out.push(head("SEARCH"));
  if (hits === null) out.push(dim("search your own rows", 1));
  else if (hits.error !== null) out.push(err(`refused: ${hits.error}`));
  else {
    out.push(dim(`"${hits.query}" · ${hits.total} hits${hits.truncated ? " (truncated)" : ""}`, 1));
    for (const m of hits.matches) out.push(line(`${m.id}:${m.line}  ${m.text}`, 1));
  }
  return out;
}

/** The store's writes, as it publishes them. */
const EVENTS = new Set(["appended", "pruned", "injected"]);

//   inputs     dump (the last `dump` reply), hits (the last search, shaped, or null)
//   outputs    rows (`storeRows` of `storeState`)
//   commands   read(), search(query)
//   services   agent (ctx.agent: call, on), page (ctx.page: onReconnect)
export class StoreVM extends ViewModel {
  dump = signal(undefined);
  hits = signal(null);
  rows = computed(() => (this.dump.value === undefined ? [] : storeRows(storeState(this.dump.value), this.hits.value)));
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

  #call(p) {
    return this.agent.call(p).catch((e) => ({ error: String(e && e.message ? e.message : e) }));
  }

  /** `dump` again. Reads may overlap (an event, a click): only the newest lands. */
  read() {
    const mine = ++this.#latest;
    return this.#call({ type: "dump" }).then((got) => {
      if (mine === this.#latest && !this.disposed) this.dump.value = got;
    });
  }

  /** A search over the caller's own rows; an empty query asks nothing. */
  search(text) {
    const query = String(text).trim();
    if (query === "") return Promise.resolve();
    return this.#call({ type: "search", query }).then((got) => {
      if (!this.disposed) this.hits.value = hitsState(query, got);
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
  const root = el("div", "ro-view store");
  ctx.body.appendChild(root);
  const bar = el("div", "bar");
  const again = el("button", "refresh", "⟳ refresh");
  again.title = "read it again";
  bar.appendChild(again);
  const ctl = el("div", "ctl");
  const body = el("div", "body");
  root.append(bar, ctl, body);
  const vm = new StoreVM({ agent: ctx.agent, page: ctx.page });
  again.addEventListener("click", () => void vm.read());
  const input = el("input");
  input.setAttribute("placeholder", "search your own rows");
  input.setAttribute("name", "query");
  const go = el("button", "", "search");
  // typing is typing: no canvas shortcut may take a key
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") void vm.search(input.value);
  });
  go.addEventListener("click", () => void vm.search(input.value));
  ctl.append(input, go);
  const off = view(body, vm, render);
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}
