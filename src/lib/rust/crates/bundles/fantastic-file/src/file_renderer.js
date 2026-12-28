// A file_bridge VIEW's renderer (`export function mount(ctx)`): one file (its text,
// paged) or one folder (its entries), with a breadcrumb that names the agents whose
// folders hold the path. `views.rs` fills the kind and path marks from the view's
// record (as JS string literals) and splices the pure header logic (`file_head.mjs`, also the canvas
// previewer's) in at the head mark, its `export` keywords dropped, so the two cannot
// drift. Everything is a call of the view's own verbs: `read` (a file), `list`
// (a folder), `watch` (its change relay), `kernel_reflect` (the agent names, sent on
// as the view).
//
// MVVM (#1100): `FileVM` holds what is shown (the agent names, the last read or listing),
// fed by the view's own replies and its change events; `render` draws it; `mount` wires them.
// On a page with the file services the VM only chooses the service.
import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";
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


const REGION_KINDS = new Set(["empty", "binary", "gone", "error", "text"]);

//   inputs     agents (the names the breadcrumb reads), state (the last read or listing: null, or
//              {kind: text|empty|binary|gone|error|entries, ...})
//   outputs    head (breadcrumb, glyph kind, name, meta), body (what the well holds)
//   commands   start, refresh, more
//   services   agent (ctx.agent: call, on), kind ("file" | "folder"), path, page (ctx.page: files, preview,
//              onReconnect)
export class FileVM extends ViewModel {
  agents = signal({});
  state = signal(null);
  #busy = false;
  #again = false;

  head = computed(() => {
    const s = this.state.value;
    const name = this.#name();
    let meta = "";
    if (this.kind === "folder") {
      if (s && s.kind === "entries") meta = s.entries.length + (s.entries.length === 1 ? " entry" : " entries");
    } else if (s) meta = s.kind === "text" ? metaOf({ name, lines: s.total }) : s.kind === "empty" ? metaOf({ name, lines: 0 }) : metaOf({ name });
    return { crumbs: trail(this.path, lookupFor(this.path, this.agents.value)), kind: this.kind, name, meta };
  });

  body = computed(() => {
    const s = this.state.value;
    if (!s) return null;
    const name = this.#name();
    const note = (title, line, cls = "") => ({ t: "note", title, line, cls });
    const items = [];
    if (s.kind === "empty") items.push(note(this.kind === "folder" ? "This folder is empty." : "This file is empty.", ""));
    else if (s.kind === "binary") items.push(note("Not a text file.", "Its content is not shown here."));
    else if (s.kind === "gone") items.push(note(name + " was deleted on disk", "It shows again if it comes back."));
    else if (s.kind === "error") items.push(this.kind === "folder" ? note("The folder could not be read.", s.error, "err") : note("The file could not be read.", s.error, "err"));
    else if (s.kind === "entries") {
      if (!s.entries.length) items.push(note("This folder is empty.", ""));
      for (const f of s.entries) items.push({ t: "entry", name: f.name + (f.type === "dir" ? "/" : ""), size: f.type !== "dir" && typeof f.size === "number" && f.size >= 0 ? sizeText(f.size) : null });
    } else {
      for (const l of s.lines) items.push({ t: "line", n: l.n, text: l.text });
      if (!s.eof) {
        items.push(note("Too large to show whole.", "Showing the first " + s.lines.length + " of " + s.total + " lines."));
        items.push({ t: "more", label: "Show " + PAGE + " more lines" });
      }
    }
    return { region: this.kind === "file" && REGION_KINDS.has(s.kind) ? name : null, items };
  });

  constructor({ agent, kind, path, page = {} }) {
    super();
    this.agent = agent;
    this.kind = kind;
    this.path = path;
    // ON A PAGE WITH THE FILE SERVICES (the canvas): a folder is the live file tree, a file
    // the previewer pinned to it
    const service = kind === "folder" ? page.files : page.preview;
    this.service = typeof service === "function" ? service : null;
    this.serviceOptions = kind === "folder" ? { root: path === "." ? "" : path } : { pinned: path };
    this.onReconnect = typeof page.onReconnect === "function" ? page.onReconnect : null;
  }

  #name() {
    const c = crumbs(this.path);
    return this.path === "" ? "project" : c[c.length - 1] || this.path;
  }

  #call(p) {
    return this.agent.call(p).then((r) => r, (e) => ({ error: String((e && e.message) || e) }));
  }

  /** The view's change relay, asked for now and on each reconnect: a restarted kernel holds none. */
  relay() {
    const ask = () => void this.#call({ type: "watch" });
    if (this.onReconnect !== null) this.own(this.onReconnect(ask));
    ask();
  }

  /** The change relay, the agent names for the breadcrumb, then the first read. */
  start() {
    this.own(
      this.agent.on((ev) => {
        if (rereads(ev, this.kind, this.path)) this.refresh();
      }),
    );
    this.relay();
    // the page's socket came back: what changed meanwhile is read
    if (this.onReconnect !== null) this.own(this.onReconnect(() => void this.refresh()));
    // the agent names for the breadcrumb: the kernel's reflect, sent on as the view
    return this.#call({ type: "kernel_reflect" })
      .then((r) => {
        if (!this.disposed && r && !r.error && r.tree && !Array.isArray(r.tree)) this.agents.value = agentsOf(r.tree);
      })
      .then(() => {
        if (!this.disposed) return this.refresh();
      });
  }

  refresh() {
    return this.kind === "folder" ? this.#list() : this.#read(0);
  }

  /** The next page of the file's lines. */
  more() {
    const s = this.state.value;
    return this.#read(s && s.kind === "text" ? s.lines.length : 0);
  }

  // one page of the file, from line `offset`; a first read (0) starts the held lines over
  #read(offset) {
    if (this.#busy) {
      if (offset === 0) this.#again = true;
      return;
    }
    this.#busy = true;
    const s0 = this.state.value;
    const held = s0 && s0.kind === "text" ? s0.lines : [];
    const keep = offset === 0 ? held.length : 0;
    return this.#call({ type: "read", path: this.path, offset, limit: Math.max(PAGE, keep) }).then((r) => {
      this.#busy = false;
      if (this.disposed) return;
      this.state.value = nextState(held, offset, r);
      // a change that landed while this read ran shows too
      if (this.#again) {
        this.#again = false;
        return this.#read(0);
      }
    });
  }

  #list() {
    return this.#call({ type: "list", path: this.path }).then((r) => {
      if (this.disposed) return;
      if (r && r.reason === "not_found") this.state.value = { kind: "gone" };
      else if (!r || typeof r.error === "string") this.state.value = { kind: "error", error: r ? r.error : "no answer" };
      else this.state.value = { kind: "entries", entries: sortedEntries(r.files) };
    });
  }
}

/** Draw `vm` into the nodes `h` (by id), again on every change of a signal it reads. */
export function render(h, vm) {
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };
  const head = vm.head.value;
  h.crumbs.textContent = "";
  head.crumbs.forEach((p, i) => {
    if (i > 0) h.crumbs.appendChild(el("span", "sep", "/"));
    h.crumbs.appendChild(el("span", i === head.crumbs.length - 1 ? "last" : "", p));
  });
  h.glyph.innerHTML = head.kind === "folder" ? FOLDER_GLYPH : FILE_GLYPH;
  h.name.textContent = head.name;
  h.meta.textContent = head.meta;
  h.body.textContent = "";
  const b = vm.body.value;
  if (b === null) return;
  const well = el("div", "well");
  if (b.region !== null) {
    well.setAttribute("role", "region");
    well.setAttribute("aria-label", b.region);
    well.tabIndex = 0;
  }
  for (const it of b.items) {
    if (it.t === "note") {
      const n = el("div", "note" + (it.cls ? " " + it.cls : ""));
      n.appendChild(el("b", "", it.title));
      if (it.line) n.appendChild(document.createTextNode(it.line));
      well.appendChild(n);
    } else if (it.t === "line") {
      const r = el("div", "ln");
      const n = el("span", "n", String(it.n));
      n.setAttribute("aria-hidden", "true");
      r.append(n, el("span", "t", it.text));
      well.appendChild(r);
    } else if (it.t === "entry") {
      const r = el("div", "ent");
      r.appendChild(el("span", "nm", it.name));
      if (it.size !== null) r.appendChild(el("span", "sz", it.size));
      well.appendChild(r);
    } else {
      const m = el("button", "more hov", it.label);
      m.type = "button";
      m.addEventListener("click", () => vm.more());
      well.appendChild(m);
    }
  }
  h.body.appendChild(well);
}

/** The key the open folders of folder view `id` are kept under. */
const openKey = (id) => "fantastic:files:" + id + ":open";

/** The tree's `state` and `persist` for folder view `id`: which folders are open, kept in `store`
 *  (the browser's, null: none), never in a record. A store that refuses is the same as none. */
export function openFolders(store, id) {
  let expanded = [];
  try {
    const kept = JSON.parse(store.getItem(openKey(id)));
    if (Array.isArray(kept)) expanded = kept.filter((p) => typeof p === "string");
  } catch {
    /* nothing kept, or nonsense */
  }
  return {
    state: { expanded },
    persist: (s) => {
      try {
        store.setItem(openKey(id), JSON.stringify(s.expanded));
      } catch {
        /* a browser that keeps nothing */
      }
    },
  };
}

export function mount(ctx) {
  const PATH = {{path}};
  const KIND = {{kind}};
  const vm = new FileVM({ agent: ctx.agent, kind: KIND, path: PATH, page: ctx.page || {} });
  if (vm.service !== null) {
    // the view's change relay first: the services hear the bridge's changes as its emits
    vm.relay();
    let store = null;
    try {
      store = localStorage;
    } catch {
      /* a browser that keeps nothing */
    }
    const kept = KIND === "folder" ? openFolders(store, ctx.id) : {};
    const off = vm.service(ctx, { ...vm.serviceOptions, ...kept });
    return () => {
      off();
      vm.dispose();
    };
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
  const off = view(nodes, vm, render);
  void vm.start();
  return () => {
    off();
    vm.dispose();
    style.remove();
  };
}
