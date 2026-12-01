// The web host's renderer: the outbound allowlist, the credential ref per host and
// the recent requests. A plain ES module (no imports, no build step), mounted by the
// page into the frame body's shadow root.

// pure
const WRITES = { GET: 1, HEAD: 1 };
function isWrite(method) { return !WRITES[String(method).toUpperCase()]; }
function statusClass(status) { return typeof status !== "number" ? "err" : status < 400 ? "ok" : "err"; }
function clock(secs) {
  const d = new Date(secs * 1000), p = (n) => (n < 10 ? "0" : "") + n;
  return p(d.getHours()) + ":" + p(d.getMinutes()) + ":" + p(d.getSeconds());
}
function credLabel(ref) { return typeof ref === "string" && ref !== "" ? ref : "none"; }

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

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const el = (tag, cls, txt) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (txt !== undefined) e.textContent = txt;
    return e;
  };
  const box = (id, cls) => { const e = el("div", cls); e.id = id; return e; };
  const refresh = el("button", "", "Refresh");
  refresh.id = "refresh";
  refresh.type = "button";
  ctx.body.append(
    el("h2", "", "Outbound hosts"), box("allow", "pills"),
    el("h2", "", "Credential per host"), box("creds", "card"),
    el("h2", "", "Recent requests"), box("recent", "card"),
    refresh,
  );
  const $ = (id) => ctx.root.getElementById(id);
  function empty(box, txt) { box.textContent = ""; box.appendChild(el("div", "empty", txt)); }
  function draw(r) {
    if (!r || typeof r !== "object" || r.error) return;
    const allow = Array.isArray(r.request_allow) ? r.request_allow : [];
    const creds = r.request_credentials && typeof r.request_credentials === "object" ? r.request_credentials : {};
    const recent = Array.isArray(r.recent_requests) ? r.recent_requests : [];
    const a = $("allow"); a.textContent = "";
    if (allow.length === 0) a.appendChild(el("span", "empty", "no outbound host: request is off"));
    allow.forEach((h) => a.appendChild(el("span", "pill", h)));
    const c = $("creds"); c.textContent = "";
    if (allow.length === 0) empty(c, "none");
    allow.forEach((h) => {
      const row = el("div", "row");
      row.appendChild(el("span", "k", h));
      row.appendChild(el("span", "v", credLabel(creds[h])));
      c.appendChild(row);
    });
    const q = $("recent"); q.textContent = "";
    if (recent.length === 0) empty(q, "none yet");
    recent.forEach((x) => {
      const row = el("div", "row");
      row.appendChild(el("span", "m" + (isWrite(x.method) ? " write" : ""), String(x.method)));
      row.appendChild(el("span", "k", String(x.host)));
      row.appendChild(el("span", "st " + statusClass(x.status), typeof x.status === "number" ? String(x.status) : "failed"));
      row.appendChild(el("span", "v", clock(x.at)));
      q.appendChild(row);
    });
  }
  let live = true;
  function load() {
    ctx.agent.call({ type: "reflect" }).then((r) => { if (live) draw(r); }).catch(() => {});
  }
  $("refresh").addEventListener("click", load);
  // the agent publishes each request it serves: re-read on that event, never on a timer
  const off = ctx.agent.on((ev) => { if (ev && ev.type === "request_served") load(); });
  load();
  return () => { live = false; off(); };
}
