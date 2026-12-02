// ram_store's renderer (`export function mount(ctx)`): owners, row and fold counts,
// and a search box over the caller's own text index. Counts only: no row body is
// drawn. It reads through its own `web_call` (`dump`, `search`) and reads again on
// the store's published writes.
// THE READ-ONLY VIEW BODY (one copy per renderer: a renderer is one module, no
// imports): a header with ⟳, rows drawn as TEXT (never markup), and the agent's
// PUBLISHED events as the live path — an event the view names reads it again.
// `spec`: name (the body's class), load(call) (the reads, through web_call),
// shape(data) → rows, events (the change events that read again), controls?(box,
// {call, redraw}).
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

/** One line of any value, cut to `n` characters. */
function brief(v, n) {
  const s = (typeof v === "string" ? v : JSON.stringify(v) ?? "").replace(/\n/g, " ");
  return s.length > n ? `${s.slice(0, n)}…` : s;
}

function mountReadView(ctx, spec) {
  const el = (tag, cls, t = "") => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (t) e.textContent = t;
    return e;
  };
  const style = el("style");
  style.textContent = RO_CSS;
  ctx.root.appendChild(style);
  const root = el("div", `ro-view ${spec.name}`);
  ctx.body.appendChild(root);
  const call = (p) => ctx.agent.call(p).catch((e) => ({ error: String(e && e.message ? e.message : e) }));
  const bar = el("div", "bar");
  const again = el("button", "refresh", "⟳ refresh");
  again.title = "read it again";
  bar.appendChild(again);
  const ctl = el("div", "ctl");
  const body = el("div", "body");
  root.append(bar, ctl, body);
  let data;
  let gone = false;
  const redraw = () => {
    if (data === undefined || gone) return;
    body.replaceChildren();
    for (const r of spec.shape(data)) body.appendChild(el("div", r.kind, `${"  ".repeat(r.depth ?? 0)}${r.text}`));
  };
  // reads may overlap (an event, a click): only the newest draws
  let latest = 0;
  const refresh = async () => {
    const mine = ++latest;
    const got = await spec.load(call);
    if (mine !== latest || gone) return;
    data = got;
    redraw();
  };
  again.addEventListener("click", () => void refresh());
  if (spec.controls) spec.controls(ctl, { call, redraw });
  // LIVE: an event the agent published, of a kind the view names, reads it again
  const named = new Set(spec.events);
  const off = ctx.agent.on((ev) => {
    if (named.has(String(asDict(ev)?.type))) void refresh();
  });
  void refresh();
  return () => {
    gone = true;
    off();
    root.remove();
    style.remove();
  };
}

// THE MODEL: a dump → owners with two numbers; a search → its hits
function storeState(reply) {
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

function hitsState(query, reply) {
  const matches = asList(asDict(reply)?.matches).map((m) => ({ id: num(m, "id") ?? 0, line: num(m, "line") ?? 0, text: str(m, "text") }));
  return {
    query,
    matches,
    total: num(reply, "total") ?? matches.length,
    truncated: asDict(reply)?.truncated === true,
    error: refusalOf(reply),
  };
}

function storeRows(s, hits) {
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

export function mount(ctx) {
  let hits = null;
  return mountReadView(ctx, {
    name: "store",
    // the store's writes, as it publishes them
    events: ["appended", "pruned", "injected"],
    load: (call) => call({ type: "dump" }),
    shape: (reply) => storeRows(storeState(reply), hits),
    controls(box, { call, redraw }) {
      const input = document.createElement("input");
      input.setAttribute("placeholder", "search your own rows");
      input.setAttribute("name", "query");
      const go = document.createElement("button");
      go.textContent = "search";
      const run = async () => {
        const query = input.value.trim();
        if (query === "") return;
        hits = hitsState(query, await call({ type: "search", query }));
        redraw();
      };
      // typing is typing: no canvas shortcut may take a key
      input.addEventListener("keydown", (e) => {
        e.stopPropagation();
        if (e.key === "Enter") void run();
      });
      go.addEventListener("click", () => void run());
      box.append(input, go);
    },
  });
}
