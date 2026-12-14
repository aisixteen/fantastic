// THE AGENT LIST'S RENDERER (`agents.tools`): the agent tree
// with each chat's state, what waits for the person, and the project's files. A plain ES module the
// page mounts (`export function mount(ctx)`, no imports, no build): its DOM lives in the frame's
// shadow root (`ctx.root`), inside `ctx.body`. It reads the agent list's own state with its plain
// `reflect` (`ctx.agent.reflect`), and the rest by the agent list's
// own verbs (`ctx.agent.call`): `tree` and `chats` (the kernel's reflect), `inquiries`
// (the person's open questions), `list`, `watch_path` and `unwatch_path` (the project's files),
// which it sends on as itself. It hears its own events with `ctx.agent.on` and talks
// to its host on the page bus, topic `sidebar`: `select {id}`, `select_file {path}`,
// `open_file`/`open_dir {path}`, `ready`, `state {state}` out, and
// `restore {state, to?}` in.
// THE HOLDERS' COUNTS (#1002): each exec agent in the tree shows its live jobs on its row ("2 jobs"),
// each scheduler its schedules and the next one's time; the page's leg reads them from the holder
// itself (`ctx.page.jobs` = the exec agent's `status`, `ctx.page.schedules` = the scheduler's `list`)
// and reads again on the holder's own events (`ctx.page.watch`), never on a timer.

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%;container-type:inline-size}
.view{height:100%;margin:0}
.view{display:flex;flex-direction:column;min-height:0;overflow:hidden;background:transparent;color:var(--fc-color-text-primary);font:13px/1.45 var(--fc-font-family-sans)}
button{font:inherit;color:inherit;cursor:pointer;border:0;background:transparent;padding:0;text-align:left}
button:focus-visible,input:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:1px}
.hov:hover{background:var(--fc-color-surface-hover)}
.head{flex:none;display:flex;align-items:center;justify-content:space-between;gap:8px;height:32px;padding:0 10px 0 12px}
.head h1{margin:0;font:600 11px/1 var(--fc-font-family-mono);letter-spacing:.5px;text-transform:uppercase;color:var(--fc-color-text-primary);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
/* a host that draws the cell's own title bar mounts the view with data-host-head */
:host([data-host-head]) .head{display:none}
:host([data-host-head]) .split{border-top:0}
.split{flex:1 1 0;min-height:0;display:flex;border-top:1px solid var(--fc-color-line-button)}
.agents{flex:1 1 0;min-width:0;display:flex;flex-direction:column;padding:12px 8px 8px;gap:14px}
.wait{flex:none;display:flex;flex-direction:column;gap:2px;padding:8px 4px 4px;border-radius:var(--fc-radius-panel);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line)}
.wait[hidden]{display:none}
.wait{margin:0 4px}
.wait h2{display:flex;align-items:center;gap:8px;margin:0;padding:0 8px 4px;font:600 11px/1.4 var(--fc-font-family-mono);letter-spacing:.5px;text-transform:uppercase;color:var(--fc-color-status-warn)}
.pill{display:grid;place-items:center;font:700 11px/1 var(--fc-font-family-sans);min-width:18px;height:18px;padding:0 5px;border-radius:var(--fc-radius-pill);text-align:center;background:var(--fc-color-status-warn);color:var(--fc-color-status-warn-on)}
.w{display:flex;align-items:center;gap:9px;width:100%;min-height:44px;padding:5px 8px;border-radius:var(--fc-radius-card)}
.w .gl{flex:none;display:grid;place-items:center;width:24px;height:24px;border-radius:var(--fc-radius-control);background:var(--fc-color-surface-raised);color:var(--fc-color-text-muted)}
.w .gl .face{width:16px}
.w .who{display:flex;flex-direction:column;flex:1;min-width:0}
.w .who b{font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.w .who span{font-size:12px;color:var(--fc-color-text-muted);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.w .age{flex:none;font:500 11px/1 var(--fc-font-family-mono);color:var(--fc-color-status-warn)}
.tools{flex:none;display:flex;flex-wrap:wrap;align-items:center;gap:6px 8px;padding:0 4px}
.sws{flex:none;margin-left:auto;display:flex;align-items:center;gap:10px}
.fl{flex:1 1 180px;min-width:0;display:flex;align-items:center;gap:7px;height:32px;padding:0 10px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);box-shadow:inset 0 0 0 1px var(--fc-color-line-button);color:var(--fc-color-text-subtle)}
.fl:focus-within{box-shadow:inset 0 0 0 1px var(--fc-color-line-selected)}
.tools input{flex:1;min-width:0;height:28px;padding:0;border:0;outline:0;background:transparent;font:inherit;font-size:12px;color:var(--fc-color-text-primary)}
.tools input:focus-visible{outline:0}
.sw{flex:none;display:flex;flex-direction:row-reverse;align-items:center;gap:7px;font-size:12px;color:var(--fc-color-text-muted)}
.sw i{position:relative;display:block;width:30px;height:18px;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-well);box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.sw i::after{content:"";position:absolute;top:2px;left:2px;width:14px;height:14px;border-radius:50%;background:var(--fc-color-text-subtle)}
.sw[aria-checked="true"] i{background:var(--fc-color-accent-base)}
.sw[aria-checked="true"] i::after{left:14px;background:var(--fc-color-accent-on)}
.scroll{flex:1 1 0;min-height:0;overflow-y:auto;overscroll-behavior:contain;scrollbar-width:none}
.tree{display:flex;flex-direction:column;gap:1px}
.r{position:relative;display:flex;align-items:center;border-radius:var(--fc-radius-card)}
.tw svg{display:block;transition:transform .12s}
.tw.open svg{transform:rotate(90deg)}
.r .tw{flex:none;display:grid;place-items:center;width:18px;height:28px;border-radius:var(--fc-radius-chip);color:var(--fc-color-text-subtle)}
.r .tw.none{visibility:hidden}
.r .main{flex:1;min-width:0;display:flex;align-items:center;gap:10px;min-height:40px;padding:4px 8px 4px 4px;border-radius:var(--fc-radius-card)}
.r .gl{position:relative;flex:none;display:grid;place-items:center;width:28px;height:28px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-well);color:var(--fc-color-text-muted)}
.r .gl svg{display:block}
.r .gl.ai{background:var(--fc-color-surface-selected)}
.face{display:block;width:18px;height:auto}
.r .two{display:flex;flex-direction:column;min-width:0;flex:1}
.r .name{font-weight:500;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.r .name.top{font-weight:600}
.r .name.tool{flex:0 1 auto}
.r .line{display:flex;align-items:center;gap:6px;min-width:0}
.r .tag{flex:none;font:10px/15px var(--fc-font-family-mono);padding:0 5px;border-radius:var(--fc-radius-chip);color:var(--fc-color-text-muted);background:var(--fc-color-surface-well)}
.r .age{flex:none;font:500 11px/1 var(--fc-font-family-mono);color:var(--fc-color-status-warn)}
.r .cnt{flex:none;font:10px/15px var(--fc-font-family-mono);color:var(--fc-color-accent-base);white-space:nowrap}
.r.f .name{color:var(--fc-color-text-muted)}
.r.f.d .name{font-weight:500;color:var(--fc-color-text-primary)}
.r .sub{font-size:12px;line-height:1.3;color:var(--fc-color-text-subtle);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.r .asks{flex:none;font:500 11px/1 var(--fc-font-family-mono);color:var(--fc-color-status-warn)}
.sub.ask{color:var(--fc-color-status-warn)}
.sub.stalled{color:color-mix(in srgb,var(--fc-color-status-warn) 40%,var(--fc-color-status-error))}
.sub.failed{color:var(--fc-color-status-error)}
.sub.done{color:var(--fc-color-status-ok)}
.pins{flex:none;display:flex;flex-direction:column;gap:1px;padding-top:6px;border-top:1px solid var(--fc-color-line-button);max-height:45%;overflow-y:auto}
.pins[hidden]{display:none}
.badge{position:absolute;right:-4px;bottom:-4px;display:none;place-items:center;box-sizing:border-box;width:13px;height:13px;border-radius:50%;font:700 9px/1 var(--fc-font-family-sans);box-shadow:0 0 0 2px var(--fc-color-surface-raised)}
.badge.ask{display:grid;background:var(--fc-color-status-warn);color:var(--fc-color-status-warn-on)}
.badge.stalled{display:grid;background:color-mix(in srgb,var(--fc-color-status-warn) 40%,var(--fc-color-status-error));color:var(--fc-color-accent-on)}
.badge.failed{display:grid;background:var(--fc-color-status-error);color:var(--fc-color-accent-on)}
.badge.done{display:grid;background:var(--fc-color-status-ok);color:var(--fc-color-status-ok-on)}
.badge.paused{display:grid;background:var(--fc-color-text-subtle);color:var(--fc-color-accent-on)}
.badge.active{display:grid;border:2px solid var(--fc-color-accent-base);border-top-color:transparent;background:var(--fc-color-surface-raised);animation:spin 1100ms linear infinite;animation-delay:var(--sd,0ms)}
.r .gl.paused .face{filter:grayscale(1) opacity(.6)}
/* the outline round a chat's tile, one per state (none at rest): a 1.5px ring 3px outside the
   tile; Working's is a ray running round it, Stalled's is dashed */
.r .gl.ol::before{content:"";position:absolute;inset:-3px;border-radius:calc(var(--fc-radius-card) + 3px);padding:1.5px;background:var(--olc);-webkit-mask:linear-gradient(#000 0 0) content-box,linear-gradient(#000 0 0);-webkit-mask-composite:xor;mask-composite:exclude;pointer-events:none}
.r .gl.ol.dash::before{background:repeating-conic-gradient(var(--olc) 0 9deg,transparent 9deg 15deg)}
.r .gl.ol.ray::before{background:conic-gradient(from var(--ray),var(--fc-color-line-selected) 0 62%,var(--fc-color-accent-base) 86%,var(--fc-color-line-selected) 100%);animation:ray 1.6s linear infinite;animation-delay:var(--rd,0ms)}
.r .gl.active{--olc:var(--fc-color-accent-base)}
.r .gl.ask{--olc:var(--fc-color-status-warn)}
.r .gl.stalled{--olc:color-mix(in srgb,var(--fc-color-status-warn) 40%,var(--fc-color-status-error))}
.r .gl.failed{--olc:var(--fc-color-status-error)}
.r .gl.paused{--olc:var(--fc-color-text-subtle)}
.r .gl.done{--olc:var(--fc-color-status-ok)}
.r.t .main{min-height:34px;padding:2px 8px 2px 4px}
.r.t .gl{width:24px;height:24px;border-radius:var(--fc-radius-control)}
.r.sel,.r.sel .main{background:var(--fc-color-surface-selected);box-shadow:inset 0 0 0 1px var(--fc-color-line-selected)}
.r.f .main{min-height:26px;gap:7px;padding:1px 8px 1px 2px}
.r.f .gl{width:14px;height:14px;background:transparent;border-radius:0}
.r.f .name{font:12px/1.3 var(--fc-font-family-mono)}
.r.f .tw{height:26px}
.gd{position:absolute;top:0;bottom:0;width:1px;background:var(--fc-color-line-button);pointer-events:none}
.go{flex:none;display:none;place-items:center;width:22px;height:22px;margin-right:4px;border-radius:var(--fc-radius-chip);color:var(--fc-color-text-subtle);font-size:12px}
.r:hover .go,.r:focus-within .go,.r.sel .go{display:grid}
.note{padding:4px 8px;font-size:12px;color:var(--fc-color-text-subtle)}
.note.err{color:var(--fc-color-status-error)}
@keyframes spin{to{transform:rotate(360deg)}}
@keyframes ray{to{--ray:360deg}}
@media (pointer:coarse){@container (max-width:520px){
.view{position:relative}
:host([data-host-head]) .head{display:flex}
.head{height:56px;padding:0 128px 0 16px}
.head h1{font:600 18px/1.3 var(--fc-font-family-sans);letter-spacing:-.01em;text-transform:none}
.split{flex-direction:column}
.agents{padding:12px 12px 0;gap:12px}
.wait{border-radius:12px}
.w{min-height:46px;gap:10px}
.w .who span{font-size:13px}
.fl{height:44px}
.tools input{height:40px;font-size:16px}
.sw{min-height:44px}
.r .tw{width:22px;height:44px}
.r .main{min-height:44px;gap:11px}
.r .gl{width:30px;height:30px}
.r .sub{font-size:13px}
.r.f .main{min-height:34px}
.r.f .tw{height:34px}
.r.f .name{font-size:13px}
.go{display:grid;width:34px;height:34px}
.pins{margin:0 -12px;padding:6px 12px 14px}
}}
@media (prefers-reduced-motion:reduce){*,.r .gl.ol.ray::before{animation:none!important}}
`;

// THE PARTS this renderer draws (`data-part`, #921): what the e2e driver addresses. A row
// stands for an agent (`data-agent`) or a file (`file:<path>`); a row is selected by `aria-selected`.
var PARTS = ["title", "agents-scroll", "agents-list", "waiting", "filter", "files-switch", "full-switch", "tree", "pins", "agent-row:", "file:", "row-main", "row-open", "row-line", "row-badge", "row-word", "in-group"];
var MARKUP = `
<header class="head"><h1 id="ttl" data-part="title">Agents</h1></header>
<div class="split">
<nav class="agents" aria-label="Agents" data-part="agents-list">
<section class="wait" id="wait" data-part="waiting" aria-label="Waiting for you" hidden></section>
<div class="tools">
<label class="fl"><svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5L14 14"/></svg><input id="filter" data-part="filter" type="search" placeholder="Filter agents and files" aria-label="Filter agents and files" autocomplete="off"></label>
<span class="sws"><button class="sw" id="sw" data-part="files-switch" type="button" role="switch" aria-checked="false" aria-label="Show files in the tree"><i></i>Files</button>
<button class="sw" id="full" data-part="full-switch" type="button" role="switch" aria-checked="false" aria-label="Show the whole kernel tree" title="Compact: each top-level agent heads a group with its subtree. Full: the whole kernel tree."><i></i>Full</button></span>
</div>
<div class="scroll" data-part="agents-scroll"><div class="tree" id="tree" data-part="tree" role="tree"></div><div class="note err" id="err" hidden></div></div>
<div class="pins" id="pins" data-part="pins" hidden></div>
</nav>
</div>
`;

/** The page-bus topic the view and its host talk on. */
var TOPIC = "sidebar";

// pure
var CHAT_REPLY_KEYS = ["tree"];
var ROOT = ".";
var IGNORED = [".git", "node_modules", "target", "dist", "__pycache__"];
function oneLine(t) { return String(t == null ? "" : t).replace(/\s+/g, " ").trim(); }
// the ids a handler_modules reply lists (tree: "ids" is a flat list of ids)
function chatSet(reply) {
  var out = {};
  var t = reply && Array.isArray(reply.tree) ? reply.tree : [];
  t.forEach(function (x) { if (typeof x === "string") out[x] = true; });
  return out;
}
// the state of a chat, the design's six: what it asks > its last phase as its agent list
// published it (none: at rest). A running pass is Working (the spinner) with its word; a
// pass's end keeps its badge until the next one.
var WORKING = { thinking: "thinking", streaming: "writing", retrying: "retrying" };
var ENDED = {
  stalled: { kind: "stalled", label: "stalled", glyph: "!" },
  failed: { kind: "failed", label: "failed", glyph: "\u00d7" },
  done: { kind: "done", label: "done", glyph: "\u2713" },
  paused: { kind: "paused", label: "paused", glyph: "II" }
};
// the outline round the tile of a chat in state `kind`: Working's runs round it (ray),
// Stalled's is dashed, each other state's is a plain ring, none at rest
function outlineOf(kind) {
  if (kind === "active") return "ol ray";
  if (kind === "stalled") return "ol dash";
  if (Object.prototype.hasOwnProperty.call(ENDED, kind) || kind === "ask") return "ol";
  return "";
}
function stateOf(phase, asks) {
  if (asks) return { kind: "ask", label: "asks you", glyph: "?" };
  phase = typeof phase === "string" ? phase : "";
  if (Object.prototype.hasOwnProperty.call(WORKING, phase)) return { kind: "active", label: WORKING[phase], glyph: "" };
  if (Object.prototype.hasOwnProperty.call(ENDED, phase)) return ENDED[phase];
  return { kind: "idle", label: "idle", glyph: "" };
}
// a chat's latest line (`line_summary {text, ts}`, `ts` in seconds) while it is recent, else ""
// (the row then shows its call state, as without a line)
var RECENT_SECS = 600;
function recentLine(line, now) {
  if (!line || typeof line.text !== "string" || typeof line.ts !== "number") return "";
  return now - line.ts <= RECENT_SECS ? oneLine(line.text) : "";
}
function countKids(n) { return n && Array.isArray(n.children) ? n.children.length : 0; }
function totalBelow(n) {
  var c = 0;
  (n && n.children || []).forEach(function (k) { c += 1 + totalBelow(k); });
  return c;
}
// a folder listing, directories first, then by name; the folders a tree hides (.git ...) are left out
function sortedListing(files) {
  return (Array.isArray(files) ? files : []).filter(function (f) { return f && typeof f.name === "string"; })
    .slice().sort(function (a, b) {
      var da = a.type === "dir" ? 0 : 1, db = b.type === "dir" ? 0 : 1;
      if (da !== db) return da - db;
      return a.name.toLowerCase() < b.name.toLowerCase() ? -1 : a.name.toLowerCase() > b.name.toLowerCase() ? 1 : 0;
    });
}
// the project folder as rows: `lists` = {path: files|undefined}, `open` = {path: true}
function fileRows(lists, open, path, depth) {
  var out = [];
  sortedListing(lists[path]).forEach(function (f) {
    var isDir = f.type === "dir";
    if (isDir && IGNORED.indexOf(f.name) >= 0) return;
    out.push({ kind: "file", path: f.path, name: f.name, dir: isDir, open: isDir && !!open[f.path], depth: depth });
    if (isDir && open[f.path]) out = out.concat(fileRows(lists, open, f.path, depth + 1));
  });
  return out;
}
// the agent tree as rows: parent order, root first, children nested in the order reflect gives them.
// `folded` = {id: true}; a folded branch shows its child count and hides what is below it.
// `files` = {on, lists, open}: with `on`, the project's files are rows INSIDE the tree, under the `files` agent.
// `opts` = {ages: {id: "12m"}, tools: true, lines: {id: {text, ts}}, counts: {id: "2 jobs"}, now: secs, filesId: "files"}: the age
// of an asking agent's oldest question; each chat's latest line, shown while recent at `now`; a holder's count
// (#1002, `countText`); with `tools` (compact, #1119), the list is
// GROUPED (#915): a top-level agent (a child of the root) heads a group at depth 0 only if it is an AI agent
// (a chat) or has one below it; inside, the AI agents show, each under its nearest shown ancestor, and an AI
// agent's direct tool children show under it; tool-only top-level agents are left out (Full shows the whole
// tree). The root's row is left out (the files agent is pinned, see pinRows).
function treeRows(root, chats, folded, status, asks, files, opts) {
  var rows = [];
  var fl = files && files.on ? files : null;
  var ages = opts && opts.ages || {};
  var lines = opts && opts.lines || {};
  var counts = opts && opts.counts || {};
  var now = opts && typeof opts.now === "number" ? opts.now : 0;
  var filesId = opts && typeof opts.filesId === "string" ? opts.filesId : "";
  var grouped = {};
  var f = opts && opts.pinned ? filesNode(root, filesId) : null;
  if (f) grouped[f.id] = true;
  var compact = !!(opts && opts.tools);
  function hasAi(n) { return (n.children || []).some(function (k) { return !!chats[k.id] || hasAi(k); }); }
  function walk(n, depth, parentAi, top) {
    if (!n || typeof n.id !== "string" || grouped[n.id]) return;
    if (compact) {
      var ai = !!chats[n.id];
      if (!(ai || (top ? hasAi(n) : parentAi))) {
        if (!top) (n.children || []).forEach(function (k) { walk(k, depth, false, false); });
        return;
      }
    }
    var kids = countKids(n);
    var fileKids = fl && filesId !== "" && n.id === filesId ? fileRows(fl.lists, fl.open, ROOT, depth + 1) : [];
    var foldable = kids > 0 || fileKids.length > 0;
    var isChat = !!chats[n.id];
    var isFolded = foldable && !!folded[n.id];
    rows.push({
      kind: "agent", id: n.id, depth: depth,
      name: String(n.display_name || n.id),
      tag: n.handler_module ? String(n.handler_module).replace(/\.tools$/, "") : "",
      chat: isChat, kids: kids, foldable: foldable, folded: isFolded,
      below: isFolded ? totalBelow(n) + fileKids.length : 0,
      asksBelow: isFolded ? asksUnder(n, asks) : 0,
      age: typeof ages[n.id] === "string" ? ages[n.id] : "",
      count: typeof counts[n.id] === "string" ? counts[n.id] : "",
      state: isChat ? stateOf(status[n.id], !!asks[n.id]) : null,
      line: isChat ? recentLine(lines[n.id], now) : ""
    });
    if (isFolded) return;
    (n.children || []).forEach(function (k) { walk(k, depth + 1, isChat, false); });
    fileKids.forEach(function (f) { rows.push(f); });
  }
  if (opts && opts.tools) (root && root.children || []).forEach(function (k) { walk(k, 0, false, true); });
  else walk(root, 0, false, false);
  return rows;
}
// the files agent: the agent the list's record names (`files_id`, handed over in its reflect), "" none
function filesNode(root, id) {
  if (!id || !root || typeof root.id !== "string") return null;
  if (root.id === id) return root;
  var kids = root.children || [];
  for (var i = 0; i < kids.length; i++) { var f = filesNode(kids[i], id); if (f) return f; }
  return null;
}
// the project's folder name: the last part of the files agent's `root` path
function projectName(rootPath) {
  var parts = String(rootPath == null ? "" : rootPath).split("/").filter(function (x) { return x !== ""; });
  return parts.length ? parts[parts.length - 1] : "";
}
// the pinned rows under the tree: the files agent, the project folder under it (with its files while they show)
// and the file views below it. `project` = the folder's name ("" leaves the folder row out).
function pinRows(root, chats, folded, status, asks, files, project, opts) {
  var f = filesNode(root, opts && opts.filesId);
  if (!f) return [];
  var rows = treeRows(f, chats, folded, status, asks, null, opts);
  rows[0].tag = "tool"; // the files agent is the files tool, whatever bundle serves it
  var on = !!(files && files.on);
  var under = [];
  if (project !== "") under.push({ kind: "project", name: project, open: on, depth: 1 });
  if (on) under = under.concat(fileRows(files.lists || {}, files.open || {}, ROOT, project !== "" ? 2 : 1));
  var at = rows.length > 0 ? 1 : 0;
  return rows.slice(0, at).concat(under, rows.slice(at));
}
// the agent the list picks for the person (a host showing nothing, or the selected agent gone): the first CHAT agent row in drawn order,
// the kernel's root and the non-chat agents (kernel_memory ...: the canvas cannot load them) left out; no chat row: nothing is picked
function firstAgentRow(rows, rootId) {
  for (var i = 0; i < rows.length; i++) if (rows[i].kind === "agent" && rows[i].chat && rows[i].id !== rootId) return rows[i].id;
  return "";
}
// is the agent `id` in the tree below `n`
function hasAgent(n, id) {
  if (!n || typeof n.id !== "string") return false;
  return n.id === id || (n.children || []).some(function (k) { return hasAgent(k, id); });
}
// how many agents below `n` have an open question
function asksUnder(n, asks) {
  var c = 0;
  (n && n.children || []).forEach(function (k) { if (k && asks[k.id]) c++; c += asksUnder(k, asks); });
  return c;
}
// the rows whose name holds `q`, and the rows above them (the branch that leads to a match)
function filterRows(rows, q) {
  q = String(q == null ? "" : q).trim().toLowerCase();
  if (!q) return rows;
  var keep = rows.map(function () { return false; });
  rows.forEach(function (r, i) {
    if (String(r.name).toLowerCase().indexOf(q) < 0) return;
    keep[i] = true;
    var d = r.depth;
    for (var j = i - 1; j >= 0 && d > 0; j--) if (rows[j].depth < d) { keep[j] = true; d = rows[j].depth; }
  });
  return rows.filter(function (r, i) { return keep[i]; });
}
// open inquiries by who asked: {asker: true}
function askers(inq) {
  var out = {};
  (inq || []).forEach(function (q) { if (q && typeof q.asker === "string") out[q.asker] = true; });
  return out;
}
// the age of each asker's oldest open question: {asker: "12m"}
function askAges(inq, now) {
  var oldest = {};
  (inq || []).forEach(function (q) {
    if (q && typeof q.asker === "string" && typeof q.ts === "number" && (oldest[q.asker] === undefined || q.ts < oldest[q.asker])) oldest[q.asker] = q.ts;
  });
  var out = {};
  Object.keys(oldest).forEach(function (a) { out[a] = ageText(oldest[a], now); });
  return out;
}
function ageText(ts, now) {
  if (typeof ts !== "number") return "";
  var s = Math.max(0, now - ts);
  return s < 60 ? "now" : s < 3600 ? Math.round(s / 60) + "m" : s < 86400 ? Math.round(s / 3600) + "h" : Math.round(s / 86400) + "d";
}
// "waiting for you": one row per open inquiry, the oldest first
function waitingRows(inq, names, now) {
  return (inq || []).filter(function (q) { return q && typeof q.asker === "string"; })
    .slice().sort(function (a, b) { return (a.ts || 0) - (b.ts || 0); })
    .map(function (q) {
      return { asker: q.asker, who: names[q.asker] || q.asker, text: oneLine(q.text), age: ageText(q.ts, now), re: q.re };
    });
}
// what the view keeps across a reload: which branches are folded, which folders are open, whether files
// show, and whether the tree is full (the whole kernel) or compact
function keptState(st) {
  return { folded: st.folded, open: st.open, filesOn: !!st.filesOn, full: !!st.full };
}
function restoredState(saved) {
  var out = { folded: {}, open: {}, filesOn: false, full: false, selected: "" };
  if (!saved || typeof saved !== "object") return out;
  if (typeof saved.selected === "string") out.selected = saved.selected;
  ["folded", "open"].forEach(function (k) {
    var m = saved[k];
    if (m && typeof m === "object") Object.keys(m).forEach(function (key) { if (m[key] === true) out[k][key] = true; });
  });
  out.filesOn = saved.filesOn === true;
  out.full = saved.full === true;
  return out;
}
// the folders to hold a watch on: the project's root and every open folder, while files show
function wantedWatches(filesOn, open) {
  if (!filesOn) return [];
  return [ROOT].concat(Object.keys(open).filter(function (p) { return open[p]; })).sort();
}
// the folder that holds `path` (the project's root for a top-level entry)
function parentOf(path) {
  var i = String(path).lastIndexOf("/");
  return i < 0 ? ROOT : path.slice(0, i);
}
// the folder to read again when an entry came or went (`files_changed {path, change}`): the
// one that holds it, when the view lists it
function changedDirs(ev, lists) {
  if (!ev || ev.type !== "files_changed" || typeof ev.path !== "string") return [];
  return [parentOf(ev.path)].filter(function (p) { return lists[p] !== undefined; });
}
// THE ONE AGENT THE VIEW WATCHES is its own (the agent list): it follows the kernel and
// publishes what the tree shows changed. What an event of it asks the view to do: "tree"
// (agents came, went or changed, or a kernel connected or left: read the tree again),
// "status" (a chat's call moved: the event carries its phase), "line" (a chat wrote a new line:
// the event carries it), "inquiries" (a question to the
// person opened or closed: read them again), "files" (an entry came or went: read its
// folder again), or "" (nothing). A watcher also receives a COPY OF EVERY CALL made to the
// agent — this view's own `reflect` of it, another client's — and a copy is never one of these
function heardOf(ev) {
  if (!ev || typeof ev !== "object" || typeof ev.type !== "string" || typeof ev.error === "string") return "";
  if (ev.type === "tree_changed") return "tree";
  if (ev.type === "status_changed") return typeof ev.agent === "string" && typeof ev.phase === "string" && ev.phase !== "" ? "status" : "";
  if (ev.type === "line_summary_changed") return typeof ev.agent === "string" && typeof ev.text === "string" && typeof ev.ts === "number" ? "line" : "";
  if (ev.type === "inquiries_changed") return "inquiries";
  if (ev.type === "files_changed") return typeof ev.path === "string" && (ev.change === "added" || ev.change === "removed") ? "files" : "";
  return "";
}
// the chats' phases after `status_changed {agent, phase}`: each chat keeps its last phase
// (a call's end, a pause) until the next one; `idle` leaves it at rest
function withPhase(phases, agent, phase) {
  var out = {};
  Object.keys(phases || {}).forEach(function (k) { if (k !== agent) out[k] = phases[k]; });
  if (phase !== "idle") out[agent] = phase;
  return out;
}
// a `status_changed` that repeats the agent's phase (`idle` is no phase) changes nothing on screen
function sameStatus(phases, agent, phase) {
  return phase === "idle" ? !(phases && Object.prototype.hasOwnProperty.call(phases, agent)) : !!phases && phases[agent] === phase;
}
// ONE CLOCK for the animations: a negative delay puts a row built at `now` where every running
// spin (period ms) is, so a rebuilt row carries on instead of restarting from 0
function animDelay(now, period) { return "-" + (now % period) + "ms"; }
// the chats' lines after `line_summary_changed {agent, text, ts}`: each chat keeps its latest
function withLine(lines, agent, text, ts) {
  var out = {};
  Object.keys(lines || {}).forEach(function (k) { if (k !== agent) out[k] = lines[k]; });
  out[agent] = { text: text, ts: ts };
  return out;
}
// THE VIEW'S STATE CHANGES (#923): what the mount's handlers change in its state, as pure functions.
// The view's state after the host's `restore {to?, state}` (null: not for this view): the agent the
// host shows is selected (no file); `selected: ""` with nothing selected asks for the first agent row;
// a kept state (it has `folded`) brings back the folds, the open folders, the files switch and full
function restoredInto(st, m, me) {
  if (!m || m.type !== "restore" || (m.to !== undefined && m.to !== me)) return null;
  var r = restoredState(m.state);
  var out = {};
  if (r.selected) { out.selected = r.selected; out.selPath = ""; }
  else if (m.state && m.state.selected === "" && !st.selected) out.first = true;
  if (m.state && m.state.folded !== undefined) { out.folded = r.folded; out.open = r.open; out.filesOn = r.filesOn; out.full = r.full; }
  return out;
}
// THE VIEW GROUPS' MARKS (#1099): the canvas says on the topic which agents are docked in a group,
// `{type: "groups", marks: {member: group}}`; null when `m` is no such message. A group is one row of its
// own; its members stay where they are in the tree and carry the mark "in group".
function groupsFrom(m) {
  if (!m || m.type !== "groups" || !m.marks || typeof m.marks !== "object") return null;
  var out = {};
  Object.keys(m.marks).forEach(function (k) { if (typeof m.marks[k] === "string") out[k] = m.marks[k]; });
  return out;
}
// a map of flags with `key` flipped (a fold, an open folder)
function flipped(map, key) {
  var out = {};
  Object.keys(map || {}).forEach(function (k) { out[k] = map[k]; });
  out[key] = !out[key];
  return out;
}
// the agent selected left the tree (deleted from the CLI or another tab): nothing is selected and the
// list selects its first agent row (null: the selection stands)
function treeLost(selected, tree) {
  return selected && tree && !hasAgent(tree, selected) ? { selected: "", first: true } : null;
}
// the watches to start (`add`) and to end (`drop`) for the folders `want`, `watching` held
function watchPlan(want, watching) {
  var have = Object.keys(watching || {});
  return {
    add: want.filter(function (p) { return !watching[p]; }),
    drop: have.filter(function (p) { return want.indexOf(p) < 0; })
  };
}
// what an event of the agent list changes (null: nothing): the chats' phases or lines (drawn at
// once), or what is due to be read (`due`: the tree, the inquiries, the folders)
function heardInto(st, due, ev) {
  var what = heardOf(ev);
  if (what === "status") return sameStatus(st.status, ev.agent, ev.phase) ? null : { status: withPhase(st.status, ev.agent, ev.phase) };
  if (what === "line") return { lines: withLine(st.lines, ev.agent, ev.text, ev.ts) };
  if (what === "") return null;
  var next = { tree: due.tree, inquiries: due.inquiries, dirs: {} };
  Object.keys(due.dirs).forEach(function (p) { next.dirs[p] = true; });
  if (what === "files") changedDirs(ev, st.lists).forEach(function (p) { next.dirs[p] = true; });
  else next[what] = true;
  return { due: next };
}
// something is due to be read
function isDue(due) { return due.tree || due.inquiries || Object.keys(due.dirs).length > 0; }
// THE HOLDERS (#1002): the agents of the tree whose row shows a count, by what they hold:
// {id: "jobs"} for an exec agent, {id: "schedules"} for a scheduler
var HOLDS = { "exec_bridge.tools": "jobs", "scheduler.tools": "schedules" };
function holdersOf(n, out) {
  if (!n || typeof n.id !== "string") return out;
  if (typeof n.handler_module === "string" && Object.prototype.hasOwnProperty.call(HOLDS, n.handler_module)) out[n.id] = HOLDS[n.handler_module];
  (n.children || []).forEach(function (k) { holdersOf(k, out); });
  return out;
}
// an exec agent's live jobs in its `status` reply (`{jobs: [{job_id, status, pty, ...}]}`): running or
// stopping (an ended job leaves); a PTY job is the terminal itself, drawn by its own view, not counted
var LIVE_JOB = { running: true, stopping: true };
function liveJobs(reply) {
  var jobs = reply && Array.isArray(reply.jobs) ? reply.jobs : [];
  return jobs.filter(function (j) { return j && j.pty !== true && Object.prototype.hasOwnProperty.call(LIVE_JOB, j.status); });
}
// a scheduler's `list` reply (`{schedules: [{next_run, paused, ...}]}`): how many schedules it holds and
// the earliest next run (seconds) of those not paused (null: none)
function scheduleSum(reply) {
  var all = reply && Array.isArray(reply.schedules) ? reply.schedules : [];
  var next = null;
  all.forEach(function (s) {
    if (!s || s.paused === true || typeof s.next_run !== "number") return;
    if (next === null || s.next_run < next) next = s.next_run;
  });
  return { n: all.length, next: next };
}
// how long until `ts` (seconds), as the row says it: "now" once due, else whole minutes, hours or days
function untilText(ts, now) {
  var s = ts - now;
  if (s <= 0) return "now";
  return s < 3600 ? Math.max(1, Math.ceil(s / 60)) + "m" : s < 86400 ? Math.round(s / 3600) + "h" : Math.round(s / 86400) + "d";
}
// a holder's count on its row, "" for none: "1 job", "2 jobs"; "3 schedules · next 5m"
function countText(kind, sum, now) {
  if (kind === "jobs") {
    var j = typeof sum === "number" ? sum : 0;
    return j === 0 ? "" : j + (j === 1 ? " job" : " jobs");
  }
  if (kind !== "schedules" || !sum || !sum.n) return "";
  return sum.n + (sum.n === 1 ? " schedule" : " schedules") + (sum.next === null ? "" : " \u00b7 next " + untilText(sum.next, now));
}
// an event of a holder that changes its count: an exec job started or ended; a schedule came, went,
// paused, resumed or fired. A job's output line (`progress`) and a COPY of a call made to the holder
// (this page's own `status` / `list` among them) change nothing.
var HOLDER_EVENTS = { jobs: ["job_started", "job_done"], schedules: ["scheduled", "unscheduled", "paused", "resumed", "schedule_fired"] };
function holderHeard(kind, ev) {
  if (!ev || typeof ev !== "object" || typeof ev.type !== "string" || typeof ev.error === "string") return false;
  return (HOLDER_EVENTS[kind] || []).indexOf(ev.type) >= 0;
}
// end pure

// The list is rebuilt whole (an empty host shrinks the box's content and the browser clamps scrollTop
// to 0). A box at the top stays at the top. Otherwise the first agent row at or below the box's top
// is the anchor: after the rebuild it is scrolled back to the same offset; if it is gone, the nearest
// row above it that is still there takes its place.
function rebuilt(box, build) {
  var top = box.scrollTop;
  var edge = 0;
  var above = [], anchor = null, off = 0;
  if (top > 0) {
    edge = box.getBoundingClientRect().top;
    var rows = box.querySelectorAll(".r[data-id]");
    for (var i = 0; i < rows.length; i++) {
      var r = rows[i].getBoundingClientRect().top;
      if (r >= edge) { anchor = rows[i].dataset.id; off = r - edge; break; }
      above.push(rows[i].dataset.id);
    }
  }
  build();
  if (!(top > 0)) { box.scrollTop = 0; return; }
  box.scrollTop = top;
  var keep = anchor === null ? [] : [anchor].concat(above.reverse());
  if (keep.length === 0) return;
  var now = box.querySelectorAll(".r[data-id]");
  for (var k = 0; k < keep.length; k++) {
    for (var j = 0; j < now.length; j++) {
      if (now[j].dataset.id !== keep[k]) continue;
      // the anchor returns to its offset; a stand-in row above it is put at the box's top
      box.scrollTop += now[j].getBoundingClientRect().top - box.getBoundingClientRect().top - (k === 0 ? off : 0);
      return;
    }
  }
}
export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = (typeof ctx.page.skin === "string" ? ctx.page.skin + "\n" : "") + STYLE;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = MARKUP;
  // the Working outline's ray turns a registered angle (`@property` is not read in a shadow root)
  try { CSS.registerProperty({ name: "--ray", syntax: "<angle>", initialValue: "0deg", inherits: false }); } catch (e) {}

  var ME = ctx.id;
  var st = { filesRoot: "", filesId: "", full: false, root: null, chats: {}, status: {}, lines: {}, inq: [], folded: {}, selected: "", selPath: "", filesOn: false, open: {}, lists: {}, filter: "", first: false, inGroup: {} };
  var watching = {};
  var $ = function (id) { return ctx.root.getElementById(id); };
  // an AI agent's face (the design's robot head, a small png inline: the view loads nothing)
  var ROBOT = '<img class="face" alt="" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACoAAAAwCAMAAABQUBiUAAABk2lDQ1BJQ0MgUHJvZmlsZQAAeJx9kc0rRGEUhx8zRD6yQFlY3AUWQkKyZCykqGlQvhbu3PlSM3fe7oykLJWtosTG18LWCksLW6WUj5I/QFbERrrOO5dmEKdO5+n3vr9zzz0v+E5MpZLFHZCys05oMGBMTE4ZpQ9U4KeOElpMK6P6g8FhJL7q93i9okjXyzbd6/f5v1EViWYsKDKE+yzlZIVnhYMLWaX5ULjWkaGEzzTHPb7RHPb4MXdnLDQAPt3TsBJmRFj3bLUSTkpYz90YSUW0rjy2Na9rDhd44wWcSs5bn3PqP6yM2uOj+r5kA4MMMUIQgzDzzJEkS5tUW5QMITkP/OHvzvkHSKNYxBFPnIS4DfpFUdIpKjwknSzaaRXupEOyR7/Nz53ntfQO9L6AfzWvhTfgeAXqb/Na4zZUL8PRmTIdMyf5JX2xGDwdyJNMQs0FlE9nYl2d3vSVASi5d93nJihdg/dV133bdd33PTHfwant7fmzF/vXMLYEw+ewuQXNcfnmzB/7KMvt4/+dlRXu/AMFQHfYB6nQZwAAAMBQTFRFpd7unNbu0+z1cKPg8+bo0en0t+nxtLS0kLjiAAD/sL7qarT/Vf//AKqqAH///7+/qqr/AAAAT+PnVdjk+/3+a6jac5fXkeXtpNjsaLTdldfqcufs//77jrnjjcfmWsridIzVcLviqOTv+vz8btrpjqbda8Tkf///WPP2bPT3AP//0vH3rLzojvL0mKziWrjckfP1p/b2hpzbqv//wuz0stnu7/X3g5virLzp0vb4f39/WsPe0eb15ez5yNfvsPb3+/flewAAAEB0Uk5Tptxt/h6NcgPmAbIDAwMCBAMA/v7//v7+/v7+/Qf8/f7+/v0u//3+Av/9Af/q0fv/+aj/A/+PRv/RVQL+VktyjsWhesMAAAMSSURBVHjajZUJe6IwEIaDV889EitCCFGIcih41XOt7f//VzuTAKK23f1U4kzeTL7k4UkILfQ6iSl9plQcSL5YELJtQY7Gk1iUBCnaCf4mVH14XsJAiZc3ftEYu/5coPEzbS07lDZSzRmluaJq+SHMgAKFORqLJG0vU1ZX4rXzJLEU/SFK9JUKmJexRcKulC6Yl+YHY4IgqfKEef0+u5XOpssWTkzgoRaYXTD2KYtOlgI8kHgicp3z2Ocs5tMPWBuJ6VJb7LMvpEukW/pK6CH9rmhZIxeCUJJUY792wNIDJS2L/Q/KiCDK66L6rPs96inSMahnGq3PvDKvQwgz/bDZlTwt869fWiPE6v5bBRpWiVGhKsTSZ9yq0FHNwKgeFLQ2MECNQsiG6+k0LJFwaoJwVKKNkUY5ZNcvqLUha4FZ9gF2dnTUKA9fjEKOtcqgH3JNEnwJLV3V4S+lAD0HgA66g64lJuSJNkbHCFCn6g15NQOW5biULYXXpcP5PDrWUYfzWhAiyvtvYIAMnGjugoFp0TmFYfWAD46cdzeIRpK7rnSqSg6iTmUG0AGguCwrkDKay6obySoA2w6fS84jREkgXfjobmftGFI3YagDGfHojAaGhfUUYC3growiGaHXDXA96TZdo+BSrjuPJHyjDqDvge/2XOnDs9dzrzQPIilhvIxws5SUwEg/0O0VLWWAqMulwoOo1fabPR8g37ClXPDl95quDALZUOYgohvr3tKsf8Ei6fZ8y7I2eFri8faTCqE0dclKHUklBH36XZyveGST5jVryGBDHzRQnNriLj75NnTYAI+RuC8H+Sq+E/W7YELFvW0EMKpna7JpiYera0PQN9++FJK2f6J3Vygc4e/XLM7QKC+NGgqp7Q3rq6pmHQW1s3EdHFvtem+FCvq+z+zxbDYba81gK+xs/05vbkO4PGZDfzgc2qsVkquVDf/94Uxd3YaIiqyJ0w8roYXdXlRlawYUsZolY4bsMiJuDejb8/Q4Xu12GrObu9WMbOmZrO8AJtWpQR73WZbtH8kbJB7OJP0Lexe4QcoX1z8AAAAASUVORK5CYII=">';
  var CHEV = '<svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 3.5L10.5 8L6 12.5"/></svg>';
  var TOOL = '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 3a3 3 0 0 0 3.2 3.9L6 13.6a1.4 1.4 0 0 1-2-2l6.7-6.7A3 3 0 0 0 9.5 3z"/></svg>';
  var FOLDER = '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M2 4.5A1.5 1.5 0 0 1 3.5 3h2.6l1.4 1.5h5A1.5 1.5 0 0 1 14 6v5.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11.5z"/></svg>';
  var FILE = '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M4 2h5l3 3v9H4z"/><path d="M9 2v3h3"/></svg>';

  function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }
  function say(msg) { var e = $("err"); e.hidden = !msg; e.textContent = msg || ""; }
  function failed(r) { return !r || typeof r !== "object" || typeof r.error === "string"; }
  // THE ONE WAY OUT: its own agent's verbs (it reads the kernel, the person's questions and the
  // project's files as itself)
  function call(p) { return ctx.agent.call(p).then(function (r) { return r; }, function () { return null; }); }
  // what the view says to its host: on the page bus, topic `sidebar` (`from` is this agent; a page with no
  // listener ignores it)
  function post(msg) { try { ctx.bus.post(TOPIC, Object.assign({ from: ME }, msg)); } catch (e) {} }
  // a drag that ended past the panel's edges left it (dropped on the canvas)
  function outside(e) { var r = ctx.body.getBoundingClientRect(); return e.clientX < r.left || e.clientY < r.top || e.clientX > r.right || e.clientY > r.bottom; }
  function keep() { post({ type: "state", state: keptState(st) }); }
  function select(id) { if (id) { st.selected = id; st.selPath = ""; post({ type: "select", id: id }); paint(); } }
  function selectPath(path) { st.selPath = path; st.selected = ""; post({ type: "select_file", path: path }); paint(); }

  function nameMap(n, out) { if (n && typeof n.id === "string") { out[n.id] = String(n.display_name || n.id); (n.children || []).forEach(function (k) { nameMap(k, out); }); } return out; }
  function glyph(inner, cls) { var g = el("span", "gl" + (cls ? " " + cls : "")); g.innerHTML = inner; return g; }
  function paintHead() {
    var n = st.root ? String(st.root.display_name || st.root.id || "") : "";
    $("ttl").textContent = n || "Agents";
  }
  function paintWait() {
    var host = $("wait"); host.textContent = "";
    var rows = waitingRows(st.inq, nameMap(st.tree, {}), Date.now() / 1000);
    host.hidden = rows.length === 0;
    if (!rows.length) return;
    var h = el("h2", "", "Waiting for you"); h.appendChild(el("span", "pill", String(rows.length)));
    host.appendChild(h);
    rows.forEach(function (w) {
      var b = el("button", "w hov"); b.type = "button";
      b.appendChild(glyph(st.chats[w.asker] ? ROBOT : TOOL, st.chats[w.asker] ? "ai" : ""));
      var who = el("span", "who"); who.appendChild(el("b", "", w.who)); who.appendChild(el("span", "", w.text));
      b.appendChild(who); b.appendChild(el("span", "age", w.age));
      b.addEventListener("click", function () { select(w.asker); });
      host.appendChild(b);
    });
  }
  function foldButton(row, foldable, folded, onFold) {
    var tw = el("button", "tw" + (foldable ? " hov" : " none") + (foldable && !folded ? " open" : ""));
    tw.type = "button";
    if (foldable) tw.innerHTML = CHEV;
    if (foldable) {
      tw.setAttribute("aria-label", (folded ? "Unfold " : "Fold ") + row.name);
      tw.setAttribute("aria-expanded", String(!folded));
      tw.addEventListener("click", function (e) { e.stopPropagation(); onFold(); });
    }
    return tw;
  }
  function agentRow(row) {
    var w = el("div", "r a" + (row.chat ? "" : " t") + (st.selected === row.id ? " sel" : ""));
    w.setAttribute("role", "treeitem"); w.dataset.id = row.id;
    w.dataset.agent = row.id; w.dataset.part = "agent-row:" + (row.chat ? "chat" : "tool"); w.setAttribute("aria-selected", String(st.selected === row.id));
    w.style.paddingLeft = (row.depth * 14) + "px";
    w.appendChild(foldButton(row, row.foldable, row.folded, function () { st.folded = flipped(st.folded, row.id); keep(); paint(); }));
    var b = el("button", "main hov"); b.type = "button"; b.title = row.id; b.dataset.part = "row-main";
    var ol = row.chat && row.state ? outlineOf(row.state.kind) : "";
    var g = glyph(row.chat ? ROBOT : st.filesId !== "" && row.id === st.filesId ? FOLDER : TOOL, row.chat ? "ai" + (ol ? " " + row.state.kind + " " + ol : "") : "");
    if (row.state && row.state.kind === "active") { var now = Date.now(); g.style.setProperty("--sd", animDelay(now, 1100)); g.style.setProperty("--rd", animDelay(now, 1600)); }
    if (row.state) { var bd = el("span", "badge " + row.state.kind, row.state.glyph); bd.dataset.part = "row-badge"; g.appendChild(bd); }
    b.appendChild(g);
    var two = el("span", "two");
    var active = row.state && row.state.kind !== "idle";
    if (row.chat) {
      two.appendChild(el("span", "name" + (row.depth === 0 ? " top" : ""), row.name));
      if (row.line) { var sub = el("span", "sub", row.line); sub.title = row.line; sub.dataset.part = "row-line"; two.appendChild(sub); }
      else if (active) { var wd = el("span", "sub " + row.state.kind, row.state.label); wd.dataset.part = "row-word"; two.appendChild(wd); }
    } else {
      var line = el("span", "line");
      line.appendChild(el("span", "name tool", row.name));
      if (row.tag) line.appendChild(el("span", "tag", row.tag));
      if (row.count) line.appendChild(el("span", "cnt", row.count));
      two.appendChild(line);
    }
    if (st.inGroup[row.id]) { var mark = el("span", "tag", "in group"); mark.title = "shown in " + st.inGroup[row.id]; mark.dataset.part = "in-group"; two.appendChild(mark); }
    b.appendChild(two);
    if (row.age) b.appendChild(el("span", "age", row.age));
    if (row.folded && row.asksBelow > 0) b.appendChild(el("span", "asks", row.asksBelow + " asks"));
    b.addEventListener("click", function () { select(row.id); });
    w.appendChild(b);
    return w;
  }
  function fileRow(row, base) {
    var w = el("div", "r f" + (row.dir ? " d" : "") + (st.selPath === row.path ? " sel" : ""));
    w.setAttribute("role", "treeitem"); w.dataset.path = row.path;
    w.dataset.part = "file:" + row.path; w.setAttribute("aria-selected", String(st.selPath === row.path));
    w.style.paddingLeft = (row.depth * 14) + "px";
    for (var d = base + 1; d <= row.depth; d++) { var gd = el("span", "gd"); gd.style.left = (d * 14 - 1) + "px"; w.appendChild(gd); }
    w.appendChild(foldButton(row, row.dir, !row.open, function () { toggleDir(row.path); }));
    var b = el("button", "main hov"); b.type = "button"; b.title = row.path; b.dataset.part = "row-main";
    b.appendChild(glyph(row.dir ? FOLDER : FILE));
    b.appendChild(el("span", "name", row.name));
    b.addEventListener("click", function () { if (row.dir) toggleDir(row.path); else selectPath(row.path); });
    w.appendChild(b);
    var go = el("button", "go hov", "↗"); go.type = "button"; go.dataset.part = "row-open"; go.title = "Open " + row.name + " on the canvas"; go.setAttribute("aria-label", "Open " + row.name + " on the canvas");
    go.addEventListener("click", function (e) { e.stopPropagation(); post({ type: row.dir ? "open_dir" : "open_file", path: row.path }); });
    w.appendChild(go);
    // a drag out of the panel onto the canvas: the same "open on the canvas" message (the
    // frame cannot see the drop point; the host places it as its own open does)
    w.draggable = true;
    w.addEventListener("dragstart", function (e) { try { e.dataTransfer.setData("text/plain", row.path); } catch (x) {} });
    w.addEventListener("dragend", function (e) {
      if (outside(e)) post({ type: row.dir ? "open_dir" : "open_file", path: row.path });
    });
    return w;
  }
  // THE HOLDERS' COUNTS (#1002): {id: {kind, sum, seq, off}}, one per exec agent and scheduler in the tree
  var holders = {};
  var page = ctx.page || {};
  var reads = typeof page.jobs === "function" && typeof page.schedules === "function" && typeof page.watch === "function";
  function holderCounts() {
    var out = {}, now = Date.now() / 1000;
    Object.keys(holders).forEach(function (id) { var t = countText(holders[id].kind, holders[id].sum, now); if (t) out[id] = t; });
    return out;
  }
  // the holder's count now, from the holder itself; a read that a later one overtook, or a refusal (the
  // page's leg holds no line on it), draws nothing
  function readHolder(id) {
    var h = holders[id];
    if (!h) return;
    var my = ++h.seq;
    Promise.resolve(h.kind === "jobs" ? page.jobs(id) : page.schedules(id)).then(function (r) {
      if (holders[id] !== h || h.seq !== my) return;
      h.sum = failed(r) ? null : h.kind === "jobs" ? liveJobs(r).length : scheduleSum(r);
      paintTree(); paintPins();
    }, function () {});
  }
  // the holders follow the tree: one that came is read and heard, one that left (or changed bundle) is dropped
  function syncHolders() {
    if (!reads) return;
    var want = st.tree ? holdersOf(st.tree, {}) : {};
    Object.keys(holders).forEach(function (id) {
      if (want[id] === holders[id].kind) return;
      holders[id].off();
      delete holders[id];
    });
    Object.keys(want).forEach(function (id) {
      if (holders[id]) return;
      var h = { kind: want[id], sum: null, seq: 0, off: function () {} };
      holders[id] = h;
      var off = page.watch(id, function (ev) { if (holders[id] === h && holderHeard(h.kind, ev)) readHolder(id); });
      if (typeof off === "function") h.off = off;
      readHolder(id);
    });
  }
  function paintTree() { rebuilt($("tree").parentNode, paintTreeRows); }
  function paintTreeRows() {
    var host = $("tree"); host.textContent = "";
    if (!st.tree) return;
    var searching = st.filter.trim() !== "";
    var rows = filterRows(treeRows(st.tree, st.chats, st.folded, st.status, askers(st.inq), { on: st.filesOn, lists: st.lists, open: st.open }, { ages: askAges(st.inq, Date.now() / 1000), tools: !searching && !st.full, pinned: !searching && !st.full, lines: st.lines, counts: holderCounts(), now: Date.now() / 1000, filesId: st.filesId }), st.filter);
    var base = 0;
    rows.forEach(function (row) {
      if (row.kind === "file") host.appendChild(fileRow(row, base));
      else { if (st.filesId !== "" && row.id === st.filesId) base = row.depth; host.appendChild(agentRow(row)); }
    });
    // the host showed nothing (it said `restore {selected: ""}`): the first agent row is selected, as a click would
    if (st.first && !searching) {
      var pick = firstAgentRow(rows, st.tree.id);
      if (pick !== "") { st.first = false; select(pick); }
    }
    if (searching && st.filesOn && st.lists[ROOT] === undefined) host.appendChild(el("div", "note", "reading the files…"));
  }
  function projectRow(row) {
    var w = el("div", "r f d");
    w.setAttribute("role", "treeitem"); w.style.paddingLeft = (row.depth * 14) + "px";
    w.appendChild(foldButton(row, true, !row.open, function () { setFiles(!st.filesOn); }));
    var b = el("button", "main hov"); b.type = "button"; b.title = st.filesRoot;
    b.appendChild(glyph(FOLDER));
    b.appendChild(el("span", "name", row.name));
    b.addEventListener("click", function () { setFiles(!st.filesOn); });
    w.appendChild(b);
    return w;
  }
  function paintPins() { rebuilt($("pins"), paintPinRows); }
  function paintPinRows() {
    var host = $("pins"); host.textContent = "";
    var searching = st.filter.trim() !== "" || st.full;
    var files = !searching && st.tree ? pinRows(st.tree, st.chats, st.folded, st.status, askers(st.inq), { on: st.filesOn, lists: st.lists, open: st.open }, projectName(st.filesRoot), { ages: askAges(st.inq, Date.now() / 1000), lines: st.lines, counts: holderCounts(), now: Date.now() / 1000, filesId: st.filesId }) : [];
    host.hidden = files.length === 0;
    if (host.hidden) return;
    files.forEach(function (row) {
      if (row.kind === "file") host.appendChild(fileRow(row, 1));
      else if (row.kind === "project") host.appendChild(projectRow(row));
      else host.appendChild(agentRow(row));
    });
    if (st.filesOn && st.lists[ROOT] === undefined && files.length) host.appendChild(el("div", "note", "reading the files…"));
  }
  function paintSwitch() { $("sw").setAttribute("aria-checked", String(st.filesOn)); $("full").setAttribute("aria-checked", String(st.full)); }
  function paint() { paintHead(); paintTree(); paintPins(); paintWait(); paintSwitch(); }

  function toggleDir(path) {
    st.open = flipped(st.open, path);
    keep(); paint(); syncFiles();
  }
  function setFiles(on) {
    st.filesOn = on; keep(); paint(); syncFiles();
  }
  function readDir(path) {
    return call({ type: "list", path: path }).then(function (r) {
      if (failed(r)) { say("files: " + (r && r.error || "no answer")); return; }
      st.lists[path] = r.files || []; paintTree(); paintPins();
    });
  }
  // the files agent holds one watch per shown folder (its `watch_path`); what came or went the
  // agent list publishes (`files_changed`)
  function syncFiles() {
    var plan = watchPlan(wantedWatches(st.filesOn, st.open), watching);
    plan.add.forEach(function (p) {
      watching[p] = true;
      call({ type: "watch_path", path: p });
      readDir(p);
    });
    plan.drop.forEach(function (p) {
      delete watching[p];
      call({ type: "unwatch_path", path: p });
    });
  }
  // the chats' call phases and latest lines now, as the agent list holds them
  function readPhases() {
    return ctx.agent.reflect().then(function (r) {
      if (failed(r)) return;
      if (r.phases && typeof r.phases === "object") st.status = r.phases;
      if (r.line_summaries && typeof r.line_summaries === "object") st.lines = r.line_summaries;
      if (typeof r.files_root === "string") st.filesRoot = r.files_root;
      st.filesId = typeof r.files_id === "string" ? r.files_id : "";
    });
  }
  function readInquiries() {
    return call({ type: "inquiries" }).then(function (r) { st.inq = failed(r) ? [] : (r.inquiries || []); });
  }
  function refreshTree() {
    return Promise.all([
      call({ type: "tree" }),
      call({ type: "chats" })
    ]).then(function (rs) {
      if (failed(rs[0])) { say("kernel reflect: " + (rs[0] && rs[0].error || "no answer")); return []; }
      say("");
      st.root = rs[0]; st.tree = rs[0].tree && !Array.isArray(rs[0].tree) ? rs[0].tree : null;
      st.chats = failed(rs[1]) ? {} : chatSet(rs[1]);
      // the agent shown (fit) left the tree (deleted from the CLI or another tab): the list selects its first agent row, as a click would
      var lost = treeLost(st.selected, st.tree);
      if (lost) { st.selected = lost.selected; st.first = lost.first; }
      syncHolders();
    });
  }
  // ONE MODEL, MANY VIEW-MODELS: the view watches ONLY its own agent, which publishes every
  // change the tree shows (`heardOf`); it reads again only what an event names — never on a timer
  var due = { tree: false, inquiries: false, dirs: {} }, reading = false;
  function heard(ev) {
    var r = heardInto(st, due, ev);
    if (!r) return;
    if (r.status) st.status = r.status;
    if (r.lines) st.lines = r.lines;
    if (r.due) { due = r.due; if (!reading) readDue(); return; }
    paintTree(); paintPins();
  }
  // what the events asked for, read once; events heard meanwhile are read right after
  function readDue() {
    reading = true;
    var d = due; due = { tree: false, inquiries: false, dirs: {} };
    Promise.all([d.tree ? refreshTree() : null, d.inquiries ? readInquiries() : null].concat(Object.keys(d.dirs).map(readDir))).then(paint, paint).then(function () {
      reading = false;
      if (isDue(due)) readDue();
    });
  }
  // THE CLOCK: the ages ("12m"), which lines are still recent and when each scheduler's next run
  // is, drawn again from what the view holds; it reads nothing
  function clock() { paintWait(); paintTree(); paintPins(); }
  // the host sends what it kept of the last visit (`restore`, on the same topic), after this view says `ready`
  var offBus = ctx.bus.on(TOPIC, function (m) {
    var g = groupsFrom(m);
    if (g) { st.inGroup = g; paintTree(); paintPins(); return; }
    var r = restoredInto(st, m, ME);
    if (!r) return;
    Object.assign(st, r);
    paint(); syncFiles();
  });
  $("sw").addEventListener("click", function () { setFiles(!st.filesOn); });
  $("full").addEventListener("click", function () { st.full = !st.full; keep(); paint(); });
  $("filter").addEventListener("input", function () { st.filter = $("filter").value; paintTree(); paintPins(); });
  post({ type: "ready" });
  paint();
  var off = ctx.agent.on(heard);
  Promise.all([refreshTree(), readPhases(), readInquiries()]).then(paint, paint);
  var ticker = setInterval(clock, 60000);

  // UNMOUNT: the events, the bus and the clock go with the frame
  return function () {
    if (typeof off === "function") off();
    if (typeof offBus === "function") offBus();
    Object.keys(holders).forEach(function (id) { holders[id].off(); });
    holders = {};
    clearInterval(ticker);
  };
}
