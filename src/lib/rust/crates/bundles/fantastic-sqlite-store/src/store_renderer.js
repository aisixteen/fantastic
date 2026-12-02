// sqlite_store's renderer (`export function mount(ctx)`): the SQLite files its
// `query` may read, as (file, size) rows. It reads the store's `reflect`
// (`ctx.agent.reflect`, the kernel's own read) and reads again on the store's
// published writes.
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

// THE STORE'S PUBLISHED WRITES: a closed list (the file grew, shrank or was replaced)
const WRITES = { appended: 1, pruned: 1, injected: 1, bytes_put: 1 };

export function mount(ctx) {
  const el = (tag, cls, txt) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (txt !== undefined) e.textContent = txt;
    return e;
  };
  const style = el("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const h1 = el("h1", "", "SQLite files this store may query");
  const sub = el("p", "sub");
  sub.id = "sub";
  const out = el("div");
  out.id = "out";
  ctx.body.append(h1, sub, out);
  const size = (n) => (typeof n !== "number" ? "missing" : n < 1024 ? n + " B" : n < 1048576 ? (n / 1024).toFixed(1) + " KB" : (n / 1048576).toFixed(1) + " MB");
  let gone = false;
  function draw(r) {
    if (gone) return;
    out.textContent = "";
    if (!r || typeof r !== "object" || typeof r.error === "string") {
      out.appendChild(el("p", "err", "Could not read the store."));
      return;
    }
    const rows = Array.isArray(r.query_allow) ? r.query_allow : [];
    sub.textContent = ctx.id + " · " + rows.length + " file" + (rows.length === 1 ? "" : "s");
    if (!rows.length) {
      out.appendChild(el("p", "empty", "No file is allowed: query_allow is empty."));
      return;
    }
    const t = el("table");
    const h = el("tr");
    h.append(el("th", "", "File"), el("th", "", "Size"));
    t.appendChild(h);
    for (const x of rows) {
      const tr = el("tr");
      tr.append(el("td", "file", String(x.file)), el("td", "size", size(x.size)));
      t.appendChild(tr);
    }
    out.appendChild(t);
  }
  // one read at a time: events heard while one runs ask for one more read after it
  let reading = false;
  let again = false;
  function load() {
    if (reading) {
      again = true;
      return;
    }
    reading = true;
    ctx.agent.reflect()
      .then(draw, () => draw(null))
      .then(() => {
        reading = false;
        if (again && !gone) {
          again = false;
          load();
        }
      });
  }
  const off = ctx.agent.on((ev) => {
    if (ev && typeof ev === "object" && typeof ev.error !== "string" && WRITES[ev.type] === 1) load();
  });
  load();
  return () => {
    gone = true;
    off();
    style.remove();
  };
}
