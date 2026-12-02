// A file_bridge VIEW's renderer (`export function mount(ctx)`): one file (its text,
// paged) or one folder (its entries), with a breadcrumb that names the agents whose
// folders hold the path. `views.rs` fills the kind and path marks from the view's
// record (as JS string literals) and splices the pure header logic (`file_head.mjs`, also the canvas
// previewer's) in at the head mark, its `export` keywords dropped, so the two cannot
// drift. Everything goes through the view's own `web_call`: `read` (a file), `list`
// (a folder), `watch` (its change relay), `kernel_reflect` (the agent names, sent on
// as the view).
/*{{head}}*/
const CSS = `
.view{height:100%;box-sizing:border-box;display:flex;flex-direction:column;min-height:0;overflow:hidden;color:var(--fc-color-text-primary);font:13px/1.45 var(--fc-font-family-sans)}
.view *{box-sizing:border-box}
button{font:inherit;color:inherit;cursor:pointer;border:0;background:transparent;padding:0}
button:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:2px}
.hov:hover{background:var(--fc-color-surface-hover)}
.crumbs{flex:none;padding:8px 16px 0;font:600 11px/1.3 var(--fc-font-family-mono);letter-spacing:.5px;text-transform:uppercase;color:var(--fc-color-text-subtle);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.crumbs span.last{color:var(--fc-color-text-primary)}
.crumbs span.sep{opacity:.55;padding:0 4px}
/* a host that draws the path in its own title bar mounts the view with data-host-head */
:host([data-host-head]) .crumbs{display:none}
header{flex:none;display:flex;align-items:center;gap:12px;padding:12px 16px;border-bottom:1px solid var(--fc-color-line-faint)}
.tile{flex:none;display:grid;place-items:center;width:40px;height:40px;border-radius:var(--fc-radius-panel);background:var(--fc-color-surface-well);color:var(--fc-color-text-muted)}
.who{flex:1;min-width:0;display:flex;flex-direction:column}
h1{margin:0;font:600 16px/1.3 var(--fc-font-family-mono);letter-spacing:-.01em;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.meta{font-size:12px;color:var(--fc-color-text-subtle)}
.meta:empty{display:none}
main{flex:1;min-height:0;display:flex;flex-direction:column;padding:12px 16px}
.well{flex:1;min-height:0;overflow:auto;padding:10px 0;border-radius:var(--fc-radius-panel);background:var(--fc-color-surface-well);box-shadow:inset 0 0 0 1px var(--fc-color-line-faint);font:12.5px/1.65 var(--fc-font-family-mono)}
.ln{display:flex;min-width:max-content}
.ln .n{flex:none;width:44px;padding-right:14px;text-align:right;color:var(--fc-color-text-subtle);user-select:none}
.ln .t{white-space:pre;padding-right:16px;color:var(--fc-color-text-primary)}
.more{display:block;margin:8px 0 0 44px;padding:2px 10px;border-radius:var(--fc-radius-control);background:var(--fc-color-surface-button);box-shadow:inset 0 0 0 1px var(--fc-color-line-button);font:12px/20px var(--fc-font-family-sans)}
.note{padding:16px;color:var(--fc-color-text-subtle);font-family:var(--fc-font-family-sans);line-height:1.6}
.note b{display:block;font-weight:600;color:var(--fc-color-text-primary)}
.note.err{margin:0;color:var(--fc-color-status-error);white-space:pre-wrap;word-break:break-word}
.ent{display:flex;align-items:center;gap:10px;min-height:28px;padding:2px 16px}
.ent .nm{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ent .sz{flex:none;font-size:11px;color:var(--fc-color-text-subtle)}
`;

// pure
// what a `read` reply means for the view: the text lines, empty, not text, gone, or an error said verbatim
function readState(r) {
  if (!r || typeof r !== "object") return { kind: "error", error: "no answer" };
  if (typeof r.error === "string") {
    if (r.reason === "not_found") return { kind: "gone" };
    if (r.reason === "bad_arg" && r.arg === "path") return { kind: "binary" };
    return { kind: "error", error: r.error };
  }
  var lines = Array.isArray(r.lines) ? r.lines : [];
  var total = typeof r.total === "number" ? r.total : lines.length;
  if (total === 0) return { kind: "empty" };
  return { kind: "text", lines: lines, total: total };
}
// the state after a page read from line `offset`: a first page replaces the lines held, a later one is added by line number;
// `eof` is true once every line of the file is held
function nextState(held, offset, r) {
  var s = readState(r);
  if (s.kind !== "text") return s;
  var by = {};
  (offset === 0 ? s.lines : held.concat(s.lines)).forEach(function (l) { by[l.n] = l; });
  s.lines = Object.keys(by).map(Number).sort(function (a, b) { return a - b; }).map(function (n) { return by[n]; });
  s.eof = s.lines.length >= s.total;
  return s;
}
// the folder's entries: folders first, then by name
function sortedEntries(files) {
  return (Array.isArray(files) ? files : []).filter(function (f) { return f && typeof f.name === "string"; }).slice().sort(function (a, b) {
    var da = a.type === "dir" ? 0 : 1, db = b.type === "dir" ? 0 : 1;
    return da !== db ? da - db : a.name < b.name ? -1 : a.name > b.name ? 1 : 0;
  });
}
// the agents below a reflect tree's root by id, with the id of the agent above each (the root itself is no step of a breadcrumb)
function agentsOf(tree) {
  var out = {};
  function walk(n, parent) {
    if (!n || typeof n.id !== "string") return;
    out[n.id] = { id: n.id, displayName: String(n.display_name || ""), parentId: parent };
    (n.children || []).forEach(function (k) { walk(k, n.id); });
  }
  ((tree && tree.children) || []).forEach(function (k) { walk(k, undefined); });
  return out;
}
// the lookup `trail` reads: the agent whose folder holds `path` (the last `agents/<id>` pair of the path
// naming a known agent), and the agents above it by their ids
function lookupFor(path, agents) {
  var segs = String(path).split("/"), home = "", info;
  for (var i = 0; i + 1 < segs.length; i++) {
    if (segs[i] === "agents" && agents[segs[i + 1]]) { home = segs.slice(0, i + 2).join("/"); info = agents[segs[i + 1]]; }
  }
  return {
    paths: function () { return home === "" ? [] : [home]; },
    agentAt: function (p) { return p === home ? info : p.charAt(0) === "#" ? agents[p.slice(1)] : undefined; },
    folderOf: function (id) { return agents[id] ? "#" + id : undefined; }
  };
}
// THE EVENTS THAT READ AGAIN, a closed list (a watcher also receives a COPY OF EVERY CALL to
// the agent, this view's own `read` / `list` / `watch` included: those carry none of these).
// A folder: an entry `added` or `removed` (an entry `changed` in place is no new listing).
// A file: any `changed` of ITS path; every real change on disk shows.
function rereads(ev, kind, own) {
  if (!ev || typeof ev !== "object" || typeof ev.error === "string") return false;
  if (kind === "folder") return ev.type === "added" || ev.type === "removed";
  return ev.type === "changed" && ev.path === own;
}
// end pure

const PAGE = 200;
const FILE_GLYPH = '<svg width="22" height="22" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 2.5h4.5l3 3V13a.5.5 0 0 1-.5.5h-7a.5.5 0 0 1-.5-.5V3a.5.5 0 0 1 .5-.5zM9 2.5v3h3"/></svg>';
const FOLDER_GLYPH = '<svg width="22" height="22" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"><path d="M2 4.5a1 1 0 0 1 1-1h3l1.5 1.5H13a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1z"/></svg>';

export function mount(ctx) {
  const PATH = {{path}};
  const KIND = {{kind}};
  // ON A PAGE WITH THE FILE SERVICES (the canvas): a folder is the live file tree, a file
  // the previewer pinned to it; every listing, read, write and watch is this view's
  // `web_call`, sent on to its bridge. Elsewhere this module draws the view itself.
  const page = ctx.page || {};
  const service = KIND === "folder" ? page.files : page.preview;
  if (typeof service === "function") {
    // the view's change relay first: the services hear the bridge's changes as its emits
    void ctx.agent.call({ type: "watch" });
    return KIND === "folder" ? service(ctx, { root: PATH === "." ? "" : PATH }) : service(ctx, { pinned: PATH });
  }
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };
  const style = el("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const nodes = {};
  const part = (tag, id, cls) => {
    const e = el(tag, cls);
    e.id = id;
    nodes[id] = e;
    return e;
  };
  const crumbsBox = part("div", "crumbs", "crumbs");
  crumbsBox.setAttribute("aria-label", "Where this is");
  const header = el("header");
  const glyph = part("span", "glyph", "tile");
  glyph.setAttribute("aria-hidden", "true");
  const who = el("div", "who");
  who.append(part("h1", "name"), part("span", "meta", "meta"));
  header.append(glyph, who);
  ctx.body.append(crumbsBox, header, part("main", "body"));
  const $ = (id) => nodes[id];
  const st = { agents: {}, lines: [], total: 0, state: null, busy: false, again: false };
  let gone = false;
  const call = (p) => ctx.agent.call(p).then((r) => r, (e) => ({ error: String((e && e.message) || e) }));
  const baseName = () => {
    const c = crumbs(PATH);
    return PATH === "" ? "project" : c[c.length - 1] || PATH;
  };
  function paintHead(meta) {
    const parts = trail(PATH, lookupFor(PATH, st.agents));
    const host = $("crumbs");
    host.textContent = "";
    parts.forEach((p, i) => {
      if (i > 0) host.appendChild(el("span", "sep", "/"));
      host.appendChild(el("span", i === parts.length - 1 ? "last" : "", p));
    });
    $("glyph").innerHTML = KIND === "folder" ? FOLDER_GLYPH : FILE_GLYPH;
    $("name").textContent = baseName();
    $("meta").textContent = meta || "";
  }
  function paintNote(host, title, line, cls) {
    const n = el("div", "note" + (cls ? " " + cls : ""));
    n.appendChild(el("b", "", title));
    if (line) n.appendChild(document.createTextNode(line));
    host.appendChild(n);
  }
  function paintFile() {
    const s = st.state;
    const body = $("body");
    body.textContent = "";
    if (!s) {
      paintHead("");
      return;
    }
    paintHead(s.kind === "text" ? metaOf({ name: baseName(), lines: s.total }) : s.kind === "empty" ? metaOf({ name: baseName(), lines: 0 }) : metaOf({ name: baseName() }));
    const well = el("div", "well");
    well.setAttribute("role", "region");
    well.setAttribute("aria-label", baseName());
    well.tabIndex = 0;
    if (s.kind === "empty") paintNote(well, "This file is empty.", "");
    else if (s.kind === "binary") paintNote(well, "Not a text file.", "Its content is not shown here.");
    else if (s.kind === "gone") paintNote(well, baseName() + " was deleted on disk", "It shows again if it comes back.");
    else if (s.kind === "error") paintNote(well, "The file could not be read.", s.error, "err");
    else {
      for (const l of st.lines) {
        const r = el("div", "ln");
        const n = el("span", "n", String(l.n));
        n.setAttribute("aria-hidden", "true");
        r.append(n, el("span", "t", l.text));
        well.appendChild(r);
      }
      if (!s.eof) {
        paintNote(well, "Too large to show whole.", "Showing the first " + st.lines.length + " of " + s.total + " lines.");
        const b = el("button", "more hov", "Show " + PAGE + " more lines");
        b.type = "button";
        b.addEventListener("click", () => read(st.lines.length));
        well.appendChild(b);
      }
    }
    body.appendChild(well);
  }
  function paintFolder() {
    const body = $("body");
    body.textContent = "";
    const s = st.state;
    if (!s) {
      paintHead("");
      return;
    }
    if (s.kind !== "entries") {
      paintHead("");
      const w = el("div", "well");
      paintNote(w, s.kind === "gone" ? baseName() + " was deleted on disk" : "The folder could not be read.", s.kind === "gone" ? "It shows again if it comes back." : s.error, s.kind === "error" ? "err" : "");
      body.appendChild(w);
      return;
    }
    paintHead(s.entries.length + (s.entries.length === 1 ? " entry" : " entries"));
    const well = el("div", "well");
    if (!s.entries.length) paintNote(well, "This folder is empty.", "");
    for (const f of s.entries) {
      const r = el("div", "ent");
      r.appendChild(el("span", "nm", f.name + (f.type === "dir" ? "/" : "")));
      if (f.type !== "dir" && typeof f.size === "number" && f.size >= 0) r.appendChild(el("span", "sz", sizeText(f.size)));
      well.appendChild(r);
    }
    body.appendChild(well);
  }
  // one page of the file, from line `offset`; a first read (0) starts the held lines over
  function read(offset) {
    if (st.busy) {
      if (offset === 0) st.again = true;
      return;
    }
    st.busy = true;
    const keep = offset === 0 ? st.lines.length : 0;
    call({ type: "read", path: PATH, offset, limit: Math.max(PAGE, keep) }).then((r) => {
      st.busy = false;
      if (gone) return;
      const s = nextState(st.lines, offset, r);
      st.lines = s.kind === "text" ? s.lines : [];
      st.state = s;
      paintFile();
      // a change that landed while this read ran shows too
      if (st.again) {
        st.again = false;
        read(0);
      }
    });
  }
  function list() {
    call({ type: "list", path: PATH }).then((r) => {
      if (gone) return;
      if (r && r.reason === "not_found") st.state = { kind: "gone" };
      else if (!r || typeof r.error === "string") st.state = { kind: "error", error: r ? r.error : "no answer" };
      else st.state = { kind: "entries", entries: sortedEntries(r.files) };
      paintFolder();
    });
  }
  const refresh = () => (KIND === "folder" ? list() : read(0));
  // the agent names for the breadcrumb: the kernel's reflect, sent on as the view
  const names = () =>
    call({ type: "kernel_reflect" }).then((r) => {
      if (r && !r.error && r.tree && !Array.isArray(r.tree)) st.agents = agentsOf(r.tree);
    });
  const off = ctx.agent.on((ev) => {
    if (rereads(ev, KIND, PATH)) refresh();
  });
  call({ type: "watch" });
  paintHead("");
  names().then(() => {
    if (gone) return;
    paintHead("");
    refresh();
  });
  return () => {
    gone = true;
    off();
    style.remove();
  };
}
