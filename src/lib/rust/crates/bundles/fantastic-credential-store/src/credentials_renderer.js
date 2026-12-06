// credential_store's renderer (`export function mount(ctx)`): ref NAMES, hosts, field
// NAMES and who may use the store. NEVER A VALUE: its `web_call` answers `list`
// (metadata only), the grants come from its plain `reflect` (`ctx.agent.reflect`),
// never `get`; the model below keeps three
// whitelisted things per ref, so nothing else of a reply can reach a row.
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

// THE MODEL
/** Names only: a list keeps its strings; an object keeps its KEYS. */
function fieldNames(v) {
  if (Array.isArray(v)) return v.filter((x) => typeof x === "string");
  const d = asDict(v);
  return d === null ? [] : Object.keys(d);
}

function credentialsState(reply) {
  const d = asDict(reply);
  const refs = asList(d?.refs).map((r) => ({
    name: str(r, "ref"),
    host: str(r, "host") || null,
    fields: fieldNames(asDict(r)?.fields),
  }));
  return { refs, loaded: d !== null && Array.isArray(d.refs), refusal: refusalOf(reply) };
}

/** caller -> verbs, from the store's own reflect (the baseline `$…` keys are left out). */
function grantsOf(reflect) {
  const m = asDict(asDict(reflect)?.callable_by);
  if (m === null) return [];
  return Object.entries(m)
    .filter(([k]) => !k.startsWith("$"))
    .map(([k, v]) => [k, typeof v === "string" ? v : asList(v).filter((x) => typeof x === "string").join(", ")]);
}

function credentialRows(s, grants) {
  const out = [];
  if (s.refusal !== null) out.push(err(`refused: ${s.refusal}`));
  out.push(head("REFS"));
  if (s.loaded && s.refs.length === 0) out.push(dim("no refs", 1));
  for (const r of s.refs) {
    out.push(line(`${r.name}  host ${r.host ?? "-"}`, 1));
    out.push(dim(`fields: ${r.fields.join(", ")}`, 2));
  }
  out.push(head("GRANTS · who may use the store"));
  if (grants.length === 0) out.push(dim("nobody named", 1));
  for (const [who, verbs] of grants) out.push(line(`${who}: ${verbs}`, 1));
  return out;
}

export function mount(ctx) {
  return mountReadView(ctx, {
    name: "credentials",
    // a ref stored or forgotten — the store publishes the ref's name, never a value
    events: ["stored", "forgotten"],
    async load(call) {
      const [list, reflect] = await Promise.all([call({ type: "list" }), ctx.agent.reflect()]);
      return { list, reflect };
    },
    shape: (d) => credentialRows(credentialsState(d.list), grantsOf(d.reflect)),
  });
}
