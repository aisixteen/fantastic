import { ViewModel, batch, computed, signal, untracked, view } from "@fantastic/client/vm.js";
import { stand } from "@fantastic/robot/stand.js";
import { FACE_CSS, faceOf, icon, iconSvg, kindOf } from "@fantastic/client/face.js";
import { faceBox } from "@fantastic/client/face_view.js";

// THE AGENT LIST'S RENDERER (`agents.tools`): the agent tree with each chat's state, what waits for
// the person, and the project's files. ONE served file (`export function mount(ctx)`): its DOM lives
// in the frame's shadow root (`ctx.root`), inside `ctx.body`. MVVM (#1100): `AgentsVM` holds what is
// shown, fed by the agent list's plain `reflect` and by the agent list's own verbs, sent on as
// itself: `tree` and `chats` (the kernel's reflect), `inquiries` (the questions the chats asked
// the person and hold open, #1260),
// `list`, `watch_path` and `unwatch_path` (the project's files). It hears its own agent's events
// and talks to its host on the page bus, topic `sidebar`: `select {id}`,
// `open_file`/`open_dir {path}`, `ready`, `state {state}`, `asks {count}` (the open questions) out; `restore {state, to?}`,
// `groups {marks}` and `show_dir {path, to?}` (a folder shown among the files, #1374) in. `render` draws it; its handlers call the view-model's commands.
// THE HOLDERS' COUNTS (#1002): each exec agent in the tree shows its live jobs on its row ("2 jobs"),
// each scheduler its schedules and the next one's time; the page's leg reads them from the holder
// itself (`ctx.page.jobs` = the exec agent's `status`, `ctx.page.schedules` = the scheduler's `list`),
// never on a timer: a scheduler's again on its own events (`ctx.page.watch`), an exec agent's when this
// agent says that a job started or ended (`status_changed`). An exec agent is not watched (#1522): that
// would bring all its jobs print, and a terminal counts a watcher as a viewer that reads it.

var CHEV = '<svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 3.5L10.5 8L6 12.5"/></svg>';

// THE MOTIONS of the list, in ms: a row that came, its badge popping, its twisty turned open or shut. Each is a
// class of the row and the keyframes of the same name (`motions` below).
var MOVES = { "m-in": 200, "m-pop": 320, "m-turn": 140, "m-shut": 140 };

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%}
.view{height:100%;margin:0;background:transparent;color:var(--fc-color-text-primary);font:14px/1.45 var(--fc-font-family-sans)}
button{font:inherit;color:inherit;cursor:pointer;border:0;background:transparent;padding:0;text-align:left}
button:focus-visible,input:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:-2px}
.hov:hover{background:var(--fc-color-surface-hover)}
/* --end: what the list leaves free at its right side; the row of what the page shows runs through it to the pane */
.agents{--end:14px;height:100%;min-width:0;display:flex;flex-direction:column;gap:10px;padding-top:8px}
.agents>:not(.scroll):not(.pins){margin-right:var(--end)}
.fl{flex:none;display:flex;align-items:center;gap:8px;height:38px;padding:0 12px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-button);color:var(--fc-color-text-muted)}
/* inside the box: it starts at the edge of the area that scrolls, which cuts off what is outside */
.fl:focus-within{box-shadow:inset 0 0 0 2px var(--fc-color-accent-base)}
.fl svg{flex:none}
.fl input{flex:1;min-width:0;height:100%;padding:0;border:0;outline:0;background:transparent;font:inherit;color:var(--fc-color-text-primary)}
.fl input::placeholder{color:var(--fc-color-text-muted);opacity:1}
/* one line for each open question; many of them scroll */
.wait{flex:none;display:grid;gap:4px;max-height:148px;overflow-y:auto;scrollbar-width:none;border-radius:var(--fc-radius-control)}
.wait[hidden]{display:none}
.w{display:flex;align-items:center;gap:8px;width:100%;height:34px;padding:0 12px 0 8px;border-radius:var(--fc-radius-control);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line);color:var(--fc-color-status-warn-text);font-size:13px}
.w:hover{box-shadow:inset 0 0 0 1px var(--fc-color-status-warn)}
.w i{flex:none;width:17px;height:17px;border-radius:50%;font:750 12px/17px var(--fc-font-family-sans);text-align:center;background:var(--fc-color-status-warn);color:var(--fc-color-status-warn-on)}
.w b{flex:0 1 auto;font-weight:650;color:var(--fc-color-text-primary);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.w span{flex:1 0 auto}
/* the list keeps the scroll place itself (rebuilt) */
.scroll,.pins{overflow-anchor:none}
.scroll{flex:1 1 0;min-height:0;overflow-y:auto;overscroll-behavior:contain;scrollbar-width:none;margin:-8px 0;padding:18px 0}
.tree{display:flex;flex-direction:column}
.r{position:relative;display:flex;align-items:stretch}
.r .main{flex:1;min-width:0;display:flex;align-items:center;gap:11px;min-height:64px;margin-right:var(--end);padding:9px 40px 9px 10px;border-radius:var(--fc-radius-panel)}
.r .main:active .gl{transform:scale(.94)}
.r .gl{--fs:40px;position:relative;flex:none;display:block;width:var(--fs);height:var(--fs)}
.two{display:grid;flex:1;min-width:0;line-height:1.32}
.name{font-weight:650;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.line{display:flex;align-items:baseline;gap:8px;min-width:0}
.sub{display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden;margin-top:1px;font-size:12.5px;line-height:1.36;color:var(--fc-color-text-muted);overflow-wrap:anywhere}
.sub em{display:inline-block;margin-right:4px;font-style:normal;font-weight:650}
.sub em::first-letter{text-transform:uppercase}
.sub em.ask,.line .asks{color:var(--fc-color-status-warn-text)}
.sub em.active{color:var(--fc-color-status-info)}
.sub em.failed{color:var(--fc-color-status-error-text)}
.line small{flex:0 1 auto;min-width:0;font-size:12px;color:var(--fc-color-text-muted);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.line .cnt{flex:none;color:var(--fc-color-accent-text)}
.r.t .main{min-height:36px;padding-block:3px;gap:10px}
.r.t .gl{--fs:26px}
.r.t .name{flex:0 1 auto;font-weight:550}
/* what the page shows: a plain row in a cell of the canvas and on a phone; beside the pane it is one piece with it */
.r.sel .main{background:var(--fc-color-surface-selected)}
@media (min-width:768px){
:host(:not([data-host-head])) .tree .r.sel{--c:18px;z-index:1}
:host(:not([data-host-head])) .tree .r.sel .main{margin-right:0;padding-right:calc(40px + var(--end));border-radius:var(--fc-radius-panel) 0 0 var(--fc-radius-panel);background:var(--fc-color-surface-sheet)}
:host(:not([data-host-head])) .tree .r.sel::before,:host(:not([data-host-head])) .tree .r.sel::after{content:"";position:absolute;right:0;width:var(--c);height:var(--c);pointer-events:none}
:host(:not([data-host-head])) .tree .r.sel::before{top:calc(-1*var(--c));background:radial-gradient(circle at 0 0,transparent calc(var(--c) - .5px),var(--fc-color-surface-sheet) var(--c))}
:host(:not([data-host-head])) .tree .r.sel::after{bottom:calc(-1*var(--c));background:radial-gradient(circle at 0 100%,transparent calc(var(--c) - .5px),var(--fc-color-surface-sheet) var(--c))}
}
.tw{flex:none;display:grid;place-items:center;border-radius:var(--fc-radius-chip);color:var(--fc-color-text-muted)}
.tw svg{display:block}
.tw.open svg{transform:rotate(90deg)}
.r.a .tw{position:absolute;right:calc(var(--end) + 6px);top:50%;width:28px;height:28px;margin-top:-14px}
.r.a .tw.none{display:none}
.badge{position:absolute;right:-5px;bottom:-4px;display:none;place-items:center;box-sizing:border-box;width:17px;height:17px;border-radius:50%;font:750 11px/1 var(--fc-font-family-sans);box-shadow:0 0 0 2.5px var(--fc-color-surface-cell)}
.badge.ask{display:grid;background:var(--fc-color-status-warn);color:var(--fc-color-status-warn-on)}
.badge.failed{display:grid;background:var(--fc-color-status-error);color:var(--fc-color-accent-on)}
.badge.done{display:grid;background:var(--fc-color-status-ok);color:var(--fc-color-status-ok-on)}
.badge.paused{display:grid;background:var(--fc-color-text-subtle);color:var(--fc-color-accent-on)}
.badge.active{display:grid;border:2px solid var(--fc-color-status-info);border-top-color:transparent;background:var(--fc-color-surface-cell);animation:spin 1100ms linear infinite;animation-delay:var(--sd,0ms)}
.gl>svg{display:block;width:100%;height:100%}
.gl.paused>.face{filter:grayscale(1) opacity(.6)}
/* the project's files */
.pins{flex:none;max-height:40%;overflow-y:auto;scrollbar-width:none}
.pins[hidden]{display:none}
.r.f{align-items:center;margin-right:var(--end);border-radius:var(--fc-radius-control)}
.r.f .main{gap:8px;min-height:28px;margin:0;padding:3px 8px 3px 4px;border-radius:var(--fc-radius-control);font:13px/1.5 var(--fc-font-family-mono)}
.r.f .gl{--fs:15px;color:var(--fc-color-text-muted)}
.r.f .gl svg{display:block;width:15px;height:15px}
.r.f .name{font-weight:400}
.r.f .tw{width:20px;height:28px}
.r.f .tw.none{visibility:hidden}
.gd{position:absolute;top:0;bottom:0;width:1px;background:var(--fc-color-line-button);pointer-events:none}
.go{flex:none;display:none;place-items:center;width:26px;height:26px;margin-right:4px;border-radius:var(--fc-radius-chip);color:var(--fc-color-text-muted);font-size:13px}
.r:hover .go,.r:focus-within .go,.r.sel .go{display:grid}
.note{padding:4px 10px;font-size:13px;color:var(--fc-color-text-muted)}
.note.err{color:var(--fc-color-status-error-text)}
/* the switches under the list */
.under{flex:none;display:flex;align-items:center;justify-content:space-between;gap:8px;font-size:13px;color:var(--fc-color-text-muted)}
.under button{display:flex;align-items:center;border-radius:var(--fc-radius-control)}
.under button:hover{background:var(--fc-color-surface-hover);color:var(--fc-color-text-primary)}
.fold{gap:6px;padding:5px 10px}
.fold[aria-checked="true"] svg{transform:rotate(90deg)}
.sw{gap:8px;padding:4px 6px}
.sw i{position:relative;display:block;flex:none;width:32px;height:19px;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-well);box-shadow:inset 0 0 0 1px var(--fc-color-text-faint)}
.sw i::after{content:"";position:absolute;top:3px;left:3px;width:13px;height:13px;border-radius:50%;background:var(--fc-color-text-muted)}
.sw[aria-checked="true"] i{background:var(--fc-color-accent-base);box-shadow:none}
.sw[aria-checked="true"] i::after{transform:translateX(13px);background:var(--fc-color-accent-on)}
/* the knob slides once a person moved it: a state the list starts with is there at once */
.sw.moved i{transition:background-color 160ms var(--fc-easing-standard)}
.sw.moved i::after{transition:transform 160ms var(--fc-easing-standard),background-color 160ms var(--fc-easing-standard)}
.fold.moved svg{transition:transform 160ms var(--fc-easing-standard)}
@keyframes spin{to{transform:rotate(360deg)}}
/* a row slides from the side, never up or down: the scroll place is read from the rows' tops (rebuilt) */
.m-in{animation:m-in ${MOVES["m-in"]}ms var(--fc-easing-standard);animation-delay:var(--m-in,0ms)}
.m-pop .badge{animation:m-pop ${MOVES["m-pop"]}ms var(--fc-easing-standard);animation-delay:var(--m-pop,0ms)}
.m-turn .tw svg{animation:m-turn ${MOVES["m-turn"]}ms var(--fc-easing-in-out);animation-delay:var(--m-turn,0ms)}
.m-shut .tw svg{animation:m-shut ${MOVES["m-shut"]}ms var(--fc-easing-in-out);animation-delay:var(--m-shut,0ms)}
@keyframes m-in{from{opacity:0;transform:translateX(-8px)}}
@keyframes m-pop{from{opacity:0;transform:scale(.4)}60%{opacity:1;transform:scale(1.25)}}
@keyframes m-turn{from{transform:rotate(0)}}
@keyframes m-shut{from{transform:rotate(90deg)}}
/* a cell of the canvas has a border of its own round the list */
:host([data-host-head]) .agents{--end:0px;padding:4px 12px 10px}
/* under a finger every target is as tall as one */
@media (max-width:767px){
.fl{height:44px}
.fl input{font-size:16px}
.w{height:42px}
.r.t .main,.r.f .main{min-height:44px}
.r.a .tw{width:44px;height:44px;margin-top:-22px;right:calc(var(--end) - 2px)}
.r.f .tw{width:28px;height:44px}
.go{display:grid;width:40px;height:40px}
.under button{min-height:40px}
}
@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
`;

// THE PARTS this renderer draws (`data-part`, #921): what the e2e driver addresses. A row
// stands for an agent (`data-agent`) or a file (`file:<path>`); a row is selected by `aria-selected`.
// A row's fold twisty is `row.fold` (it says `aria-expanded`); a row of the Waiting for you box is
// `waiting.row`, standing for the agent that asks (`data-agent`). An agent row's picture is in `row-face`.
var PARTS = ["agents-scroll", "agents-list", "waiting", "filter", "files-switch", "full-switch", "tree", "pins", "agent-row:", "file:", "row-main", "row-open", "row-line", "row-badge", "row-face", "row-word", "in-group", "row.fold", "waiting.row"];
var MARKUP = `
<nav class="agents" aria-label="Agents" data-part="agents-list">
<label class="fl"><svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5L14 14"/></svg><input id="filter" data-part="filter" type="search" placeholder="Find agents and files" aria-label="Find agents and files"></label>
<section class="wait" id="wait" data-part="waiting" aria-label="Waiting for you" hidden></section>
<div class="scroll" data-part="agents-scroll"><div class="tree" id="tree" data-part="tree" role="tree"></div><div class="note err" id="err" hidden></div></div>
<div class="pins" id="pins" data-part="pins" hidden></div>
<div class="under"><button class="fold" id="sw" data-part="files-switch" type="button" role="switch" aria-checked="false" aria-label="Show files in the tree">${CHEV}Files</button>
<button class="sw" id="full" data-part="full-switch" type="button" role="switch" aria-checked="false" aria-label="Show the whole kernel tree" title="Compact: each top-level agent heads a group with its subtree. Full: the whole kernel tree."><i></i>Full</button></div>
</nav>
`;

/** The page-bus topic the view and its host talk on. */
var TOPIC = "sidebar";

var CHAT_REPLY_KEYS = ["tree"];
var ROOT = ".";
var IGNORED = [".git", "node_modules", "target", "dist", "__pycache__"];
export function oneLine(t) { return String(t == null ? "" : t).replace(/\s+/g, " ").trim(); }
// the ids a handler_modules reply lists (tree: "ids" is a flat list of ids)
export function chatSet(reply) {
  var out = {};
  var t = reply && Array.isArray(reply.tree) ? reply.tree : [];
  t.forEach(function (x) { if (typeof x === "string") out[x] = true; });
  return out;
}
// the state of a chat: what it asks > its last phase as its agent list
// published it (none: at rest). A running pass is Working (the spinner) with its word; a
// pass's end keeps its badge until the next one.
// `waiting`: the model stopped and a reply to one of its calls is still out, so it is not done
var WORKING = { thinking: "thinking", streaming: "writing", retrying: "retrying", waiting: "waiting" };
var ENDED = {
  failed: { kind: "failed", label: "failed", glyph: "\u00d7" },
  done: { kind: "done", label: "done", glyph: "\u2713" },
  paused: { kind: "paused", label: "paused", glyph: "II" }
};
export function stateOf(phase, asks) {
  if (asks) return { kind: "ask", label: "asks you", glyph: "?" };
  phase = typeof phase === "string" ? phase : "";
  if (Object.prototype.hasOwnProperty.call(WORKING, phase)) return { kind: "active", label: WORKING[phase], glyph: "" };
  if (Object.prototype.hasOwnProperty.call(ENDED, phase)) return ENDED[phase];
  return { kind: "idle", label: "idle", glyph: "" };
}
// a chat's latest line (`line_summary {text, ts}`, `ts` in seconds) while it is recent, else ""
// (the row then shows its call state, as without a line)
var RECENT_SECS = 600;
export function recentLine(line, now) {
  if (!line || typeof line.text !== "string" || typeof line.ts !== "number") return "";
  return now - line.ts <= RECENT_SECS ? oneLine(line.text) : "";
}
export function countKids(n) { return n && Array.isArray(n.children) ? n.children.length : 0; }
export function totalBelow(n) {
  var c = 0;
  (n && n.children || []).forEach(function (k) { c += 1 + totalBelow(k); });
  return c;
}
// a folder listing, directories first, then by name; the folders a tree hides (.git ...) are left out
export function sortedListing(files) {
  return (Array.isArray(files) ? files : []).filter(function (f) { return f && typeof f.name === "string"; })
    .slice().sort(function (a, b) {
      var da = a.type === "dir" ? 0 : 1, db = b.type === "dir" ? 0 : 1;
      if (da !== db) return da - db;
      return a.name.toLowerCase() < b.name.toLowerCase() ? -1 : a.name.toLowerCase() > b.name.toLowerCase() ? 1 : 0;
    });
}
// the project folder as rows: `lists` = {path: files|undefined}, `open` = {path: true}
export function fileRows(lists, open, path, depth) {
  var out = [];
  sortedListing(lists[path]).forEach(function (f) {
    var isDir = f.type === "dir";
    if (isDir && IGNORED.indexOf(f.name) >= 0) return;
    out.push({ kind: "file", path: f.path, name: f.name, dir: isDir, open: isDir && !!open[f.path], depth: depth });
    if (isDir && open[f.path]) out = out.concat(fileRows(lists, open, f.path, depth + 1));
  });
  return out;
}
// the files' rows of `files` ({on, lists, open}) from `depth` on, made once for each such object: a listing is not
// sorted again because a chat changed
var laid = new WeakMap();
function shownFiles(files, depth) {
  var at = laid.get(files);
  if (!at) laid.set(files, at = {});
  return at[depth] || (at[depth] = fileRows(files.lists || {}, files.open || {}, ROOT, depth));
}
// the agent tree as rows: parent order, root first, children nested in the order reflect gives them.
// `folded` = {id: true}; a folded branch shows its child count and hides what is below it.
// `files` = {on, lists, open}: with `on`, the project's files are rows INSIDE the tree, under the `files` agent.
// `opts` = {tools: true, lines: {id: {text, ts}}, counts: {id: "2 jobs"}, now: secs, filesId: "files"}: the age
// of an asking agent's oldest question; each chat's latest line, shown while recent at `now`; a holder's count
// (#1002, `countText`); with `tools` (compact, #1119), the list is
// GROUPED (#915): a top-level agent (a child of the root) heads a group at depth 0 only if it is an AI agent
// (a chat) or has one below it; inside, the AI agents show, each under its nearest shown ancestor, and an AI
// agent's direct tool children show under it; tool-only top-level agents are left out (Full shows the whole
// tree). The root's row is left out (the files agent is pinned, see pinRows).
export function treeRows(root, chats, folded, status, asks, files, opts) {
  var rows = [];
  var fl = files && files.on ? files : null;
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
    var fileKids = fl && filesId !== "" && n.id === filesId ? shownFiles(fl, depth + 1) : [];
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
export function filesNode(root, id) {
  if (!id || !root || typeof root.id !== "string") return null;
  if (root.id === id) return root;
  var kids = root.children || [];
  for (var i = 0; i < kids.length; i++) { var f = filesNode(kids[i], id); if (f) return f; }
  return null;
}
// the project's folder name: the last part of the files agent's `root` path
export function projectName(rootPath) {
  var parts = String(rootPath == null ? "" : rootPath).split("/").filter(function (x) { return x !== ""; });
  return parts.length ? parts[parts.length - 1] : "";
}
// the pinned rows under the tree: the files agent, the project folder under it (with its files while they show)
// and the file views below it. `project` = the folder's name ("" leaves the folder row out).
export function pinRows(root, chats, folded, status, asks, files, project, opts) {
  var f = filesNode(root, opts && opts.filesId);
  if (!f) return [];
  var rows = treeRows(f, chats, folded, status, asks, null, opts);
  rows[0].tag = "tool"; // the files agent is the files tool, whatever bundle serves it
  var on = !!(files && files.on);
  var under = [];
  if (project !== "") under.push({ kind: "project", name: project, open: on, depth: 1 });
  if (on) under = under.concat(shownFiles(files, project !== "" ? 2 : 1));
  var at = rows.length > 0 ? 1 : 0;
  return rows.slice(0, at).concat(under, rows.slice(at));
}
// the agent the list picks for the person (a host showing nothing, or the selected agent gone): the first CHAT agent row in drawn order,
// the kernel's root and the non-chat agents (kernel_memory ...: the canvas cannot load them) left out; no chat row: nothing is picked
export function firstAgentRow(rows, rootId) {
  for (var i = 0; i < rows.length; i++) if (rows[i].kind === "agent" && rows[i].chat && rows[i].id !== rootId) return rows[i].id;
  return "";
}
// AT THE START (#1327): the host shows an agent the list has no row for (the compact list leaves out a
// top-level agent with no AI agent below it), so no row would be marked: the list picks its first chat
// row instead, as a click would. `rows`: the list's rows and pins with nothing folded and no filter.
// False when the agent has a row, or the list has no chat row to pick
export function startsOnFirst(shown, rows, rootId) {
  if (!shown) return false;
  for (var i = 0; i < rows.length; i++) if (rows[i].kind === "agent" && rows[i].id === shown) return false;
  return firstAgentRow(rows, rootId) !== "";
}
// is the agent `id` in the tree below `n`
export function hasAgent(n, id) {
  if (!n || typeof n.id !== "string") return false;
  return n.id === id || (n.children || []).some(function (k) { return hasAgent(k, id); });
}
// how many agents below `n` have an open question
export function asksUnder(n, asks) {
  var c = 0;
  (n && n.children || []).forEach(function (k) { if (k && asks[k.id]) c++; c += asksUnder(k, asks); });
  return c;
}
// the rows whose name holds `q`, and the rows above them (the branch that leads to a match)
export function filterRows(rows, q) {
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
export function askers(inq) {
  var out = {};
  (inq || []).forEach(function (q) { if (q && typeof q.asker === "string") out[q.asker] = true; });
  return out;
}
// the age of each asker's oldest open question: {asker: "12m"}
export function askAges(inq, now) {
  var oldest = {};
  (inq || []).forEach(function (q) {
    if (q && typeof q.asker === "string" && typeof q.ts === "number" && (oldest[q.asker] === undefined || q.ts < oldest[q.asker])) oldest[q.asker] = q.ts;
  });
  var out = {};
  Object.keys(oldest).forEach(function (a) { out[a] = ageText(oldest[a], now); });
  return out;
}
export function ageText(ts, now) {
  if (typeof ts !== "number") return "";
  var s = Math.max(0, now - ts);
  return s < 60 ? "now" : s < 3600 ? Math.round(s / 60) + "m" : s < 86400 ? Math.round(s / 3600) + "h" : Math.round(s / 86400) + "d";
}
// "waiting for you": one row per open inquiry, the oldest first
export function waitingRows(inq, names, now) {
  return (inq || []).filter(function (q) { return q && typeof q.asker === "string"; })
    .slice().sort(function (a, b) { return (a.ts || 0) - (b.ts || 0); })
    .map(function (q) {
      return { asker: q.asker, who: names[q.asker] || q.asker, text: oneLine(q.text), age: ageText(q.ts, now), re: q.re };
    });
}
// what the view keeps across a reload: which branches are folded, which folders are open, whether files
// show, and whether the tree is full (the whole kernel) or compact
export function keptState(st) {
  return { folded: st.folded, open: st.open, filesOn: !!st.filesOn, full: !!st.full };
}
export function restoredState(saved) {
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
export function wantedWatches(filesOn, open) {
  if (!filesOn) return [];
  return [ROOT].concat(Object.keys(open).filter(function (p) { return open[p]; })).sort();
}
// the folder that holds `path` (the project's root for a top-level entry)
export function parentOf(path) {
  var i = String(path).lastIndexOf("/");
  return i < 0 ? ROOT : path.slice(0, i);
}
// the folders to read again when an entry came or went (`files_changed {path, change}`): the
// one that holds it, when the view lists it, and the entry itself, when it is an open folder that came
export function changedDirs(ev, lists, open) {
  if (!ev || ev.type !== "files_changed" || typeof ev.path !== "string") return [];
  var dirs = [parentOf(ev.path)].filter(function (p) { return lists[p] !== undefined; });
  return ev.change === "added" && open[ev.path] ? dirs.concat(ev.path) : dirs;
}
// THE ONE AGENT THE VIEW WATCHES is its own (the agent list): it follows the kernel and
// publishes what the tree shows changed. What an event of it asks the view to do: "tree"
// (agents came, went or changed, or a kernel connected or left: read the tree again),
// "status" (a chat's call moved: the event carries its phase), "line" (a chat wrote a new line:
// the event carries it), "inquiries" (a question a chat asked the
// person opened or closed, the chat's own event: read them again), "files" (an entry came or went: read its
// folder again), or "" (nothing). A watcher also receives a COPY OF EVERY CALL made to the
// agent — this view's own `reflect` of it, another client's — and a copy is never one of these
export function heardOf(ev) {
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
export function withPhase(phases, agent, phase) {
  var out = {};
  Object.keys(phases || {}).forEach(function (k) { if (k !== agent) out[k] = phases[k]; });
  if (phase !== "idle") out[agent] = phase;
  return out;
}
// a `status_changed` that repeats the agent's phase (`idle` is no phase) changes nothing on screen
export function sameStatus(phases, agent, phase) {
  return phase === "idle" ? !(phases && Object.prototype.hasOwnProperty.call(phases, agent)) : !!phases && phases[agent] === phase;
}
// ONE CLOCK for the animations: a negative delay puts a row built at `now` where every running
// spin (period ms) is, so a rebuilt row carries on instead of restarting from 0
export function animDelay(now, period) { return "-" + (now % period) + "ms"; }
// the chats' lines after `line_summary_changed {agent, text, ts}`: each chat keeps its latest
export function withLine(lines, agent, text, ts) {
  var out = {};
  Object.keys(lines || {}).forEach(function (k) { if (k !== agent) out[k] = lines[k]; });
  out[agent] = { text: text, ts: ts };
  return out;
}
// THE VIEW'S STATE CHANGES (#923): what the view-model's commands change in its state, as pure functions.
// The view's state after the host's `restore {to?, state}` (null: not for this view): the agent the
// host shows is selected (no file); `selected: ""` with nothing selected asks for the first agent row;
// a kept state (it has `folded`) brings back the folds, the open folders, the files switch and full
export function restoredInto(st, m, me) {
  if (!m || m.type !== "restore" || (m.to !== undefined && m.to !== me)) return null;
  var r = restoredState(m.state);
  var out = {};
  if (r.selected) { out.selected = r.selected; out.selPath = ""; }
  else if (m.state && m.state.selected === "" && !st.selected) out.first = true;
  if (m.state && m.state.folded !== undefined) { out.folded = r.folded; out.open = r.open; out.filesOn = r.filesOn; out.full = r.full; }
  return out;
}
// A FOLDER TO SHOW (#1374): the page says on the topic `{type: "show_dir", path, to?}` (a folder a chat's answer names,
// opened by its button): the files show, every folder above it and the folder itself are open, and its row is marked
// beside the agent the page shows; null when `m` is no such message or names another list. `path` is the project path ("": the project's folder).
export function shownDir(open, m, me) {
  if (!m || m.type !== "show_dir" || typeof m.path !== "string" || (m.to !== undefined && m.to !== me)) return null;
  var out = {};
  Object.keys(open || {}).forEach(function (k) { out[k] = open[k]; });
  var parts = m.path.split("/").filter(function (x) { return x !== "" && x !== "."; });
  for (var i = 1; i <= parts.length; i++) out[parts.slice(0, i).join("/")] = true;
  return { filesOn: true, open: out, selPath: parts.join("/") };
}
// THE VIEW GROUPS' MARKS (#1099): the canvas says on the topic which agents are docked in a group,
// `{type: "groups", marks: {member: group}}`; null when `m` is no such message. A group is one row of its
// own; its members stay where they are in the tree and carry the mark "in group".
export function groupsFrom(m) {
  if (!m || m.type !== "groups" || !m.marks || typeof m.marks !== "object") return null;
  var out = {};
  Object.keys(m.marks).forEach(function (k) { if (typeof m.marks[k] === "string") out[k] = m.marks[k]; });
  return out;
}
// a map of flags with `key` flipped (a fold, an open folder)
export function flipped(map, key) {
  var out = {};
  Object.keys(map || {}).forEach(function (k) { out[k] = map[k]; });
  out[key] = !out[key];
  return out;
}
// the agent selected left the tree (deleted from the CLI or another tab): nothing is selected and the
// list selects its first agent row (null: the selection stands)
export function treeLost(selected, tree) {
  return selected && tree && !hasAgent(tree, selected) ? { selected: "", first: true } : null;
}
// the watches to start (`add`) and to end (`drop`) for the folders `want`, `watching` held
export function watchPlan(want, watching) {
  var have = Object.keys(watching || {});
  return {
    add: want.filter(function (p) { return !watching[p]; }),
    drop: have.filter(function (p) { return want.indexOf(p) < 0; })
  };
}
// what an event of the agent list changes (null: nothing): the chats' phases or lines (drawn at
// once), or what is due to be read (`due`: the tree, the inquiries, the folders)
export function heardInto(st, due, ev) {
  var what = heardOf(ev);
  if (what === "status") return sameStatus(st.status, ev.agent, ev.phase) ? null : { status: withPhase(st.status, ev.agent, ev.phase) };
  if (what === "line") return { lines: withLine(st.lines, ev.agent, ev.text, ev.ts) };
  if (what === "") return null;
  var next = { tree: due.tree, inquiries: due.inquiries, dirs: {} };
  Object.keys(due.dirs).forEach(function (p) { next.dirs[p] = true; });
  if (what === "files") changedDirs(ev, st.lists, st.open).forEach(function (p) { next.dirs[p] = true; });
  else next[what] = true;
  return { due: next };
}
// something is due to be read
export function isDue(due) { return due.tree || due.inquiries || Object.keys(due.dirs).length > 0; }
// THE HOLDERS (#1002): the agents of the tree whose row shows a count, by what they hold:
// {id: "jobs"} for an exec agent, {id: "schedules"} for a scheduler
var HOLDS = { "exec_bridge.tools": "jobs", "scheduler.tools": "schedules" };
export function holdersOf(n, out) {
  if (!n || typeof n.id !== "string") return out;
  if (typeof n.handler_module === "string" && Object.prototype.hasOwnProperty.call(HOLDS, n.handler_module)) out[n.id] = HOLDS[n.handler_module];
  (n.children || []).forEach(function (k) { holdersOf(k, out); });
  return out;
}
// an exec agent's live jobs in its `status` reply (`{jobs: [{job_id, status, pty, ...}]}`): running or
// stopping (an ended job leaves); a PTY job is the terminal itself, drawn by its own view, not counted
var LIVE_JOB = { running: true, stopping: true };
export function liveJobs(reply) {
  var jobs = reply && Array.isArray(reply.jobs) ? reply.jobs : [];
  return jobs.filter(function (j) { return j && j.pty !== true && Object.prototype.hasOwnProperty.call(LIVE_JOB, j.status); });
}
// a scheduler's `list` reply (`{schedules: [{next_run, paused, ...}]}`): how many schedules it holds and
// the earliest next run (seconds) of those not paused (null: none)
export function scheduleSum(reply) {
  var all = reply && Array.isArray(reply.schedules) ? reply.schedules : [];
  var next = null;
  all.forEach(function (s) {
    if (!s || s.paused === true || typeof s.next_run !== "number") return;
    if (next === null || s.next_run < next) next = s.next_run;
  });
  return { n: all.length, next: next };
}
// how long until `ts` (seconds), as the row says it: "now" once due, else whole minutes, hours or days
export function untilText(ts, now) {
  var s = ts - now;
  if (s <= 0) return "now";
  return s < 3600 ? Math.max(1, Math.ceil(s / 60)) + "m" : s < 86400 ? Math.round(s / 3600) + "h" : Math.round(s / 86400) + "d";
}
// a holder's count on its row, "" for none: "1 job", "2 jobs"; "3 schedules · next 5m"
export function countText(kind, sum, now) {
  if (kind === "jobs") {
    var j = typeof sum === "number" ? sum : 0;
    return j === 0 ? "" : j + (j === 1 ? " job" : " jobs");
  }
  if (kind !== "schedules" || !sum || !sum.n) return "";
  return sum.n + (sum.n === 1 ? " schedule" : " schedules") + (sum.next === null ? "" : " \u00b7 next " + untilText(sum.next, now));
}
// an event of a scheduler that changes its count: a schedule came, went, paused, resumed or fired. A COPY
// of a call made to it (this page's own `list` among them) changes nothing.
var SCHEDULER_EVENTS = ["scheduled", "unscheduled", "paused", "resumed", "schedule_fired"];
export function schedulesHeard(ev) {
  if (!ev || typeof ev !== "object" || typeof ev.type !== "string" || typeof ev.error === "string") return false;
  return SCHEDULER_EVENTS.indexOf(ev.type) >= 0;
}

// the names of the tree's agents: {id: display name}
function nameMap(n, out) {
  if (n && typeof n.id === "string") {
    out[n.id] = String(n.display_name || n.id);
    (n.children || []).forEach(function (k) { nameMap(k, out); });
  }
  return out;
}
function failed(r) { return !r || typeof r !== "object" || typeof r.error === "string"; }
function nothingDue() { return { tree: false, inquiries: false, dirs: {} }; }
// what a restore sets (`restoredInto`'s keys, each an input of the view-model)
var RESTORED = ["selected", "selPath", "first", "folded", "open", "filesOn", "full"];

//   inputs     what the agent list said: head (its `tree` reply), tree, chats, status (each chat's
//              phase), lines (each chat's latest line), inq (the open questions), filesRoot,
//              filesId, lists (the folders read), sums (each holder's count), error; what the
//              person picked: folded, open, selected, selPath, filesOn, full, filter, first (pick
//              the first chat row); what the canvas said: inGroup; tick (the clock's minute)
//   outputs    title, waiting, rows (the tree), pins, counts, searching, treeNote, pinsNote
//   commands   select, openOnCanvas, fold, toggleDir, setFiles, toggleFull, setFilter, ready,
//              heard (an event of its agent), told (a message on the bus), read (all again: on
//              each reconnect of the page's socket)
//   services   agent (ctx.agent: call, reflect, on), bus (ctx.bus: post, on), id, page (ctx.page:
//              jobs, schedules, watch, onReconnect), clock (now, setInterval, clearInterval)
export class AgentsVM extends ViewModel {
  tree = signal(null);
  chats = signal({});
  // the colour of each chat's robot that has one of its own ({id: name}); null: not read yet
  robots = signal(null);
  status = signal({});
  lines = signal({});
  inq = signal([]);
  filesRoot = signal("");
  filesId = signal("");
  // the agent list has said which files agent it names (the pins are known from then on)
  named = signal(false);
  // the list's first reflect was answered, whatever it said
  asked = signal(false);
  lists = signal({});
  sums = signal({});
  error = signal("");
  folded = signal({});
  open = signal({});
  selected = signal("");
  selPath = signal("");
  filesOn = signal(false);
  full = signal(false);
  filter = signal("");
  first = signal(false);
  inGroup = signal({});
  tick = signal(0);
  // the pointer is down on the list: it is not drawn again until it is up (`holdPressed`)
  held = signal(false);

  searching = computed(() => this.filter.value.trim() !== "");
  // THE CLOCK: the ages ("12m"), which lines are still recent and when each scheduler's next run is,
  // drawn again on its minute from what the view-model holds; it reads nothing
  counts = computed(() => {
    this.tick.value;
    var now = this.#secs(), sums = this.sums.value, out = {};
    Object.keys(sums).forEach(function (id) { var t = countText(sums[id].kind, sums[id].sum, now); if (t) out[id] = t; });
    return out;
  });
  waiting = computed(() => {
    this.tick.value;
    return waitingRows(this.inq.value, nameMap(this.tree.value, {}), this.#secs());
  });
  // each agent the SHORT list has a row for (the whole tree's switch, folds and the filter aside), with its picture:
  // what the page's other views show for that agent (`ctx.page.face`, #1312). Null until the tree is read and the
  // list's reflect, which names the files agent, was answered: the rows are not known yet
  faces = computed(() => {
    var tree = this.tree.value, out = {};
    if (!tree || !this.asked.value) return null;
    var chats = this.chats.value, filesId = this.filesId.value, robots = this.robots.value || {};
    var rows = treeRows(tree, chats, {}, {}, {}, null, { tools: true, pinned: true, filesId: filesId });
    rows.concat(pinRows(tree, chats, {}, {}, {}, null, "", { filesId: filesId })).forEach(function (r) {
      if (r.kind === "agent") out[r.id] = pictureOf(r, filesId !== "" && r.id === filesId, robots[r.id] || "generic");
    });
    return out;
  });
  /** Agent `id`'s picture as its row in the short list has it; null: that list has no row for it; undefined: its
   *  rows are not read yet. */
  face(id) {
    var all = this.faces.value;
    if (all === null) return undefined;
    return all[id] === undefined ? null : all[id];
  }

  // what is shown of the project's files: one object until that changes (`shownFiles`)
  files = computed(() => ({ on: this.filesOn.value, lists: this.lists.value, open: this.open.value }));
  rows = computed(() => {
    this.tick.value;
    var tree = this.tree.value;
    if (!tree) return [];
    var now = this.#secs(), inq = this.inq.value, compact = !this.searching.value && !this.full.value;
    var opts = { tools: compact, pinned: compact, lines: this.lines.value, counts: this.counts.value, now: now, filesId: this.filesId.value };
    return filterRows(treeRows(tree, this.chats.value, this.folded.value, this.status.value, askers(inq), this.files.value, opts), this.filter.value);
  });
  pins = computed(() => {
    this.tick.value;
    var tree = this.tree.value;
    if (this.searching.value || this.full.value || !tree) return [];
    var now = this.#secs(), inq = this.inq.value;
    var opts = { lines: this.lines.value, counts: this.counts.value, now: now, filesId: this.filesId.value };
    return pinRows(tree, this.chats.value, this.folded.value, this.status.value, askers(inq), this.files.value, projectName(this.filesRoot.value), opts);
  });
  // "reading the files…" under the tree (a search over files not read yet) and under the pins
  treeNote = computed(() => this.searching.value && this.filesOn.value && this.lists.value[ROOT] === undefined);
  pinsNote = computed(() => this.filesOn.value && this.lists.value[ROOT] === undefined && this.pins.value.length > 0);

  // the person has picked nothing in the list and the host has named no agent yet: the first agent the
  // host names decides where the list starts (`startsOnFirst`), once
  #start = true;
  #due = nothingDue();
  #reading = false;
  #watching = {};
  // each folder's listings: how many were asked for, and the newest one answered (answers may come out of order)
  #listed = {};
  #filesRead = false;
  // the reads out whose rows were there before this view, or changed while it was away (its start, a restored
  // state, a reconnect)
  #hushed = 0;
  // THE HOLDERS (#1002): {id: {kind, seq, off}}, one per exec agent and scheduler in the tree
  #holders = {};
  #reads = false;

  constructor({ agent, bus, id, page = {}, clock = null }) {
    super();
    this.agent = agent;
    this.bus = bus;
    this.id = id;
    this.page = page || {};
    this.clock = clock || { now: function () { return Date.now(); }, setInterval: function (f, ms) { return setInterval(f, ms); }, clearInterval: function (t) { clearInterval(t); } };
    this.#reads = typeof this.page.jobs === "function" && typeof this.page.schedules === "function" && typeof this.page.watch === "function";
    this.own(() => {
      var hs = this.#holders;
      this.#holders = {};
      Object.keys(hs).forEach(function (k) { hs[k].off(); });
    });
    // the host showed nothing (it said `restore {selected: ""}`), or the selected agent left: the first
    // chat row is selected, as a click would
    this.effect(() => this.#pickFirst());
    // the host is told how many questions are open: its button counts them where the list is not drawn
    var told = 0;
    this.effect(() => {
      var n = this.waiting.value.length;
      if (n !== told) this.#post({ type: "asks", count: told = n });
    });
    // the page's other views ask this list for an agent's picture
    if (typeof this.page.faces === "function") this.own(this.page.faces((id) => this.face(id)));
    // the host shows an agent the list has no row for, at the start: the first chat row, the same way
    this.effect(() => this.#startOnFirst());
    // the host sends what it kept of the last visit (`restore`), after this view says `ready`
    this.#hold(bus.on(TOPIC, (m) => this.told(m)));
    this.ready();
    // ONE MODEL, MANY VIEW-MODELS: the view watches ONLY its own agent, which publishes every change the
    // tree shows (`heardOf`); it reads again only what an event names, never on a timer
    this.#hold(agent.on((ev) => this.heard(ev)));
    // the page's socket came back: what changed meanwhile is read
    if (typeof this.page.onReconnect === "function") this.#hold(this.page.onReconnect(() => this.read()));
    this.#stillWhile(Promise.all([this.#refreshTree(), this.#readPhases(), this.#readInquiries()]));
    var t = this.clock.setInterval(() => { this.tick.value = this.tick.peek() + 1; }, 60000);
    this.own(() => this.clock.clearInterval(t));
  }

  /** Everything the list shows, read again: the tree, the phases, the questions, the open folders (watched
   *  again first: a restarted kernel holds no watch) and each holder's count (the page's socket came back, and what changed meanwhile is read). */
  read() {
    Object.keys(this.#holders).forEach((id) => this.#readHolder(id));
    return this.#stillWhile(Promise.all([this.#refreshTree(), this.#readPhases(), this.#readInquiries(), this.#rereadDirs()]));
  }

  /** True while what is read is no news to the person: nothing in the list moves. */
  get still() { return this.#hushed > 0; }
  #stillWhile(p) {
    var end = () => { this.#hushed--; };
    this.#hushed++;
    p.then(end, end);
    return p;
  }

  /** Say to the host that the list is here (it answers with `restore`). */
  ready() { this.#post({ type: "ready" }); }

  /** The person picked agent `id`. */
  select(id) {
    if (!id) return;
    this.#start = false;
    batch(() => { this.selected.value = id; this.selPath.value = ""; });
    this.#post({ type: "select", id: id });
  }

  /** Fold or unfold the branch of agent `id`. */
  fold(id) {
    this.folded.value = flipped(this.folded.peek(), id);
    this.#keep();
  }

  /** Open or close the folder `path`. */
  toggleDir(path) {
    this.open.value = flipped(this.open.peek(), path);
    this.#keep();
    this.#syncFiles();
  }

  /** Show the project's files in the tree, or not. */
  setFiles(on) {
    this.filesOn.value = !!on;
    this.#keep();
    this.#syncFiles();
  }

  /** The whole kernel tree, or the compact one. */
  toggleFull() {
    this.full.value = !this.full.peek();
    this.#keep();
  }

  setFilter(q) { this.filter.value = String(q == null ? "" : q); }

  /** Open `path` on the canvas (a click on a file's name, its ↗, a drag out of the panel): its row is
   *  the one selected. Not `open`: that is the open folders' signal, an own field that would hide a
   *  method of that name. */
  openOnCanvas(path, dir) {
    this.#start = false;
    batch(() => { this.selPath.value = path; this.selected.value = ""; });
    this.#post({ type: dir ? "open_dir" : "open_file", path: path });
  }

  /** An event of its agent: a phase or a line now, or what is due to be read. */
  heard(ev) {
    // an exec agent's job started or ended: its count is read, it has no state of its own here
    if (heardOf(ev) === "status" && this.#holders[ev.agent]) return this.#readHolder(ev.agent);
    // a folder followed whose first listing is still out counts as listed: what came is in none it asked for before
    var lists = Object.assign({}, this.#watching, this.lists.peek());
    var st = { status: this.status.peek(), lines: this.lines.peek(), lists: lists, open: this.open.peek() };
    var r = heardInto(st, this.#due, ev);
    if (!r) return;
    batch(() => {
      if (r.status) this.status.value = r.status;
      if (r.lines) this.lines.value = r.lines;
    });
    if (r.due) {
      this.#due = r.due;
      if (!this.#reading) this.#readDue();
    }
  }

  /** A message on the topic: the canvas's groups, or the host's restore. */
  told(m) {
    var g = groupsFrom(m);
    if (g) {
      this.inGroup.value = g;
      return;
    }
    var d = shownDir(this.open.peek(), m, this.id);
    if (d) {
      batch(() => { this.filesOn.value = true; this.open.value = d.open; this.selPath.value = d.selPath; });
      this.#keep();
      this.#syncFiles();
      return;
    }
    var r = restoredInto({ selected: this.selected.peek() }, m, this.id);
    if (!r) return;
    this.#hushed++;
    batch(() => { RESTORED.forEach((k) => { if (Object.prototype.hasOwnProperty.call(r, k)) this[k].value = r[k]; }); });
    this.#hushed--;
    this.#stillWhile(this.#syncFiles());
  }

  #secs() { return this.clock.now() / 1000; }
  #hold(off) { if (typeof off === "function") this.own(off); }
  // what the view says to its host: on the page bus, topic `sidebar` (`from` is this agent; a page
  // with no listener ignores it)
  #post(msg) { try { this.bus.post(TOPIC, Object.assign({ from: this.id }, msg)); } catch (e) {} }
  #keep() {
    this.#post({ type: "state", state: keptState({ folded: this.folded.peek(), open: this.open.peek(), filesOn: this.filesOn.peek(), full: this.full.peek() }) });
  }
  // THE ONE WAY OUT: its own agent's verbs (it reads the kernel, the person's questions and the
  // project's files as itself); a refusal of the call itself is no reply
  #call(p) { return this.agent.call(p).then(function (r) { return r; }, function () { return null; }); }

  #pickFirst() {
    if (!this.first.value || this.searching.value) return;
    var tree = this.tree.value;
    if (!tree) return;
    var pick = firstAgentRow(this.rows.value, tree.id);
    if (pick === "") return;
    untracked(() => batch(() => { this.first.value = false; this.select(pick); }));
  }

  #startOnFirst() {
    var tree = this.tree.value, shown = this.selected.value, chats = this.chats.value, compact = !this.full.value, pins = this.pins.value;
    if (!this.#start || !tree || !shown || !this.named.value) return;
    this.#start = false;
    var rows = treeRows(tree, chats, {}, {}, {}, null, { tools: compact, pinned: compact, filesId: this.filesId.value });
    if (!startsOnFirst(shown, rows.concat(pins), tree.id)) return;
    untracked(() => batch(() => { this.selected.value = ""; this.first.value = true; }));
  }

  #refreshTree() {
    return Promise.all([this.#call({ type: "tree" }), this.#call({ type: "chats" })]).then((rs) => {
      if (this.disposed) return;
      if (failed(rs[0])) {
        this.error.value = "kernel reflect: " + ((rs[0] && rs[0].error) || "no answer");
        return;
      }
      batch(() => {
        this.error.value = "";
        var tree = rs[0].tree && !Array.isArray(rs[0].tree) ? rs[0].tree : null;
        this.tree.value = tree;
        this.chats.value = failed(rs[1]) ? {} : chatSet(rs[1]);
        // the agent shown (fit) left the tree (deleted from the CLI or another tab): the list selects
        // its first agent row, as a click would
        var lost = treeLost(this.selected.peek(), tree);
        if (lost) { this.selected.value = lost.selected; this.first.value = lost.first; }
      });
      this.#syncHolders();
    });
  }

  // the chats' call phases and latest lines now, as the agent list holds them
  #readPhases() {
    return this.agent.reflect().then((r) => {
      if (this.disposed) return;
      if (failed(r)) return void (this.asked.value = true);
      batch(() => {
        if (r.phases && typeof r.phases === "object") this.status.value = r.phases;
        if (r.line_summaries && typeof r.line_summaries === "object") this.lines.value = r.line_summaries;
      });
      this.#takeFiles(r);
    }, () => { if (!this.disposed) this.asked.value = true; });
  }

  // the files agent the agent list names now and the folder it serves (another agent changes both with
  // `update_agent`, which the agent list hears as a change of the tree)
  #readFiles() {
    return this.agent.reflect().then((r) => { if (!this.disposed && !failed(r)) this.#takeFiles(r); }, function () {});
  }
  // another agent or folder than the one shown: every folder held is watched there, then read
  #takeFiles(r) {
    var root = typeof r.files_root === "string" ? r.files_root : this.filesRoot.peek();
    var id = typeof r.files_id === "string" ? r.files_id : "";
    var moved = this.#filesRead && (root !== this.filesRoot.peek() || id !== this.filesId.peek());
    this.#filesRead = true;
    batch(() => { this.filesRoot.value = root; this.filesId.value = id; this.named.value = true; this.asked.value = true; this.robots.value = r.robots || {}; });
    if (moved) this.#rereadDirs();
  }
  #rereadDirs() { return Promise.all(Object.keys(this.#watching).map((p) => this.#watchDir(p).then(() => this.#readDir(p)))); }

  #readInquiries() {
    return this.#call({ type: "inquiries" }).then((r) => {
      if (!this.disposed) this.inq.value = failed(r) ? [] : r.inquiries || [];
    });
  }

  #readDir(path) {
    var seen = (this.#listed[path] ||= { asked: 0, read: 0 }), my = ++seen.asked;
    return this.#call({ type: "list", path: path }).then((r) => {
      // a listing asked for later is answered: this one says what the folder held before it
      if (this.disposed || my < seen.read) return;
      seen.read = my;
      if (failed(r)) {
        // an open folder that is not there now (deleted, or of a project folder left) is no error; it stays
        // open, for when it is back
        if (path !== ROOT && r && r.reason === "not_found") return;
        this.error.value = "files: " + ((r && r.error) || "no answer");
        return;
      }
      var lists = Object.assign({}, this.lists.peek());
      lists[path] = r.files || [];
      this.lists.value = lists;
    });
  }

  // the files agent holds one watch per shown folder (its `watch_path`); what came or went the agent
  // list publishes (`files_changed`)
  #watchDir(path) { return this.#call({ type: "watch_path", path: path }); }
  #syncFiles() {
    var plan = watchPlan(wantedWatches(this.filesOn.peek(), this.open.peek()), this.#watching);
    // followed first, then listed: a file made in between is in the listing
    var read = plan.add.map((p) => {
      this.#watching[p] = true;
      return this.#watchDir(p).then(() => this.#readDir(p));
    });
    plan.drop.forEach((p) => {
      delete this.#watching[p];
      this.#call({ type: "unwatch_path", path: p });
    });
    return Promise.all(read);
  }

  // what the events asked for, read once; events heard meanwhile are read right after
  #readDue() {
    this.#reading = true;
    var d = this.#due;
    this.#due = nothingDue();
    var after = () => {
      this.#reading = false;
      if (!this.disposed && isDue(this.#due)) this.#readDue();
    };
    var reads = [d.tree ? this.#refreshTree() : null, d.tree ? this.#readFiles() : null, d.inquiries ? this.#readInquiries() : null];
    Promise.all(reads.concat(Object.keys(d.dirs).map((p) => this.#readDir(p)))).then(after, after);
  }

  // the holders follow the tree: one that came is read (and a scheduler heard), one that left (or changed bundle)
  // is dropped
  #syncHolders() {
    if (!this.#reads || this.disposed) return;
    var tree = this.tree.peek();
    var want = tree ? holdersOf(tree, {}) : {};
    var hs = this.#holders;
    var sums = this.sums.peek(), left = false;
    Object.keys(hs).forEach(function (id) {
      if (want[id] === hs[id].kind) return;
      hs[id].off();
      delete hs[id];
      if (Object.prototype.hasOwnProperty.call(sums, id)) { sums = Object.assign({}, sums); delete sums[id]; left = true; }
    });
    if (left) this.sums.value = sums;
    Object.keys(want).forEach((id) => {
      if (hs[id]) return;
      var h = { kind: want[id], seq: 0, off: function () {} };
      hs[id] = h;
      if (h.kind === "schedules") {
        var off = this.page.watch(id, (ev) => { if (this.#holders[id] === h && schedulesHeard(ev)) this.#readHolder(id); });
        if (typeof off === "function") h.off = off;
      }
      this.#readHolder(id);
    });
  }

  // the holder's count now, from the holder itself; a read that a later one overtook, or a refusal
  // (the page's leg holds no line on it), draws nothing
  #readHolder(id) {
    var h = this.#holders[id];
    if (!h) return;
    var my = ++h.seq;
    Promise.resolve(h.kind === "jobs" ? this.page.jobs(id) : this.page.schedules(id)).then((r) => {
      if (this.#holders[id] !== h || h.seq !== my) return;
      var sums = Object.assign({}, this.sums.peek());
      sums[id] = { kind: h.kind, sum: failed(r) ? null : h.kind === "jobs" ? liveJobs(r).length : scheduleSum(r) };
      this.sums.value = sums;
    }, function () {});
  }
}

// `build` changes the rows in `box`. A box at the top stays at the top. Otherwise the first agent row at or below the box's top
// is the anchor: after the rebuild it is scrolled back to the same offset; if it is gone, the nearest
// row above it that is still there takes its place.
export function rebuilt(box, build) {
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

// WHAT MOVES IN A REDRAWN LIST: a row that changed is made anew, so each list (`host`) remembers its last
// drawing, and only what differs from it moves: a row that was not there comes in, a badge whose state changed
// pops, a twisty that was turned turns. Nothing moves in a list's first drawing, in what a filter leaves, or while
// the view reads what was there before it (`vm.still`). A motion under way when its row is made anew goes on from
// where it was, as the spins do; a row that stays keeps its own.
var drawings = new WeakMap();
export function motions(host, vm) {
  var last = drawings.get(host), now = vm.clock.now(), filter = vm.filter.value, still = !last || vm.still;
  var rows = new Map();
  drawings.set(host, { rows: rows, filter: filter });
  function play(w, cls, since) {
    if (!(now - since < MOVES[cls])) return;
    w.className += " " + cls;
    w.style.setProperty("--" + cls, "-" + (now - since) + "ms");
  }
  // a motion that has played is taken off: a list hidden and shown again would play it again
  function rest(w, r) {
    [["m-in", r.came], ["m-pop", r.popped], ["m-turn", r.turned], ["m-shut", r.turned]].forEach(function (p) {
      if (!(now - p[1] < MOVES[p[0]])) w.className = w.className.replace(" " + p[0], "");
    });
  }
  // row `w` of `key`; `m`: the state its badge shows, whether its twisty is open (undefined: it has none);
  // `stays`: it is the row of the last drawing
  return function (key, w, m, stays) {
    var was = last && last.rows.get(key);
    if (stays) {
      if (was) rows.set(key, was);
      if (was && w.className.indexOf(" m-") >= 0) rest(w, was);
      return;
    }
    var r = { came: -Infinity, turned: -Infinity, popped: -Infinity, state: m.state, open: m.open };
    if (was) {
      r.came = was.came;
      r.popped = was.state === m.state ? was.popped : still ? -Infinity : now;
      r.turned = was.open === m.open || was.open === undefined ? was.turned : still ? -Infinity : now;
    } else if (!still && last.filter === filter) r.came = now;
    rows.set(key, r);
    play(w, "m-in", r.came);
    // a working chat's badge spins (`active`)
    if (m.state !== "active") play(w, "m-pop", r.popped);
    if (m.open !== undefined) play(w, m.open ? "m-turn" : "m-shut", r.turned);
  };
}

var FOLDER = '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M2 4.5A1.5 1.5 0 0 1 3.5 3h2.6l1.4 1.5h5A1.5 1.5 0 0 1 14 6v5.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11.5z"/></svg>';
var FILE = '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M4 2h5l3 3v9H4z"/><path d="M9 2v3h3"/></svg>';

function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }
// the picture of the agent of `row` as one drawing (what other views stand by its name): a chat's face, the files agent's tree,
// any other agent's kind; and the same in the list's own row
var handlerOf = function (row) { return row.tag + ".tools"; };
export function pictureOf(row, files, robot) { return files && !row.chat ? iconSvg("tree") : faceOf(handlerOf(row), row.chat, robot); }
// A CHAT'S ROBOT IS KEPT OVER THE DRAWINGS: each list (`host`) has the box of every chat it drew, and puts it into the new row
var boxes = new WeakMap();
var MOOD = { thinking: "thinking", writing: "writing", retrying: "retrying", waiting: "waiting" };
export function moodOf(state) {
  if (!state) return "idle";
  if (state.kind === "ask") return "asks";
  if (state.kind === "active") return MOOD[state.label] || "thinking";
  return state.kind === "done" || state.kind === "failed" ? state.kind : "idle";
}
function rowFace(host, vm, row, files) {
  if (!row.chat) {
    var tool = faceBox(handlerOf(row), false);
    if (files) tool.innerHTML = icon("tree");
    return tool;
  }
  var kept = boxes.get(host), robots = vm.robots.value;
  if (!kept) boxes.set(host, kept = new Map());
  var box = kept.get(row.id);
  if (!box) kept.set(row.id, box = faceBox(handlerOf(row), true));
  if (robots) stand(box, { skin: robots[row.id] || "generic", mood: moodOf(row.state), of: row.id, list: true });
  return box;
}
function glyph(inner, cls) { var g = el("span", "gl" + (cls ? " " + cls : "")); g.innerHTML = inner; return g; }
function foldButton(row, foldable, folded, onFold) {
  var tw = el("button", "tw" + (foldable ? " hov" : " none") + (foldable && !folded ? " open" : ""));
  tw.type = "button";
  if (foldable) tw.innerHTML = CHEV;
  if (foldable) {
    tw.setAttribute("aria-label", (folded ? "Unfold " : "Fold ") + row.name);
    tw.setAttribute("aria-expanded", String(!folded));
    tw.dataset.part = "row.fold";
    tw.addEventListener("click", function (e) { e.stopPropagation(); onFold(); });
  }
  return tw;
}
function waitRows(host, vm) {
  host.textContent = "";
  var rows = vm.waiting.value, moves = motions(host, vm);
  host.hidden = rows.length === 0;
  rows.forEach(function (w) {
    var b = el("button", "w"); b.type = "button"; b.dataset.part = "waiting.row"; b.dataset.agent = w.asker; b.dataset.whole = w.text;
    b.appendChild(el("i", "", "?")); b.appendChild(el("b", "", w.who)); b.appendChild(el("span", "", "asks you")); b.appendChild(el("small", "", w.age));
    b.addEventListener("click", function () { vm.select(w.asker); });
    moves(w.asker + "\n" + w.text, b, {});
    host.appendChild(b);
  });
}
// the oldest open question of agent `id`
function askedBy(waiting, id) {
  for (var i = 0; i < waiting.length; i++) if (waiting[i].asker === id) return waiting[i].text;
  return "";
}
function agentRow(host, vm, row, moves) {
  var selected = vm.selected.value, filesId = vm.filesId.value, inGroup = vm.inGroup.value;
  var w = el("div", "r a" + (row.chat ? "" : " t") + (selected === row.id ? " sel" : ""));
  w.setAttribute("role", "treeitem"); w.dataset.id = row.id;
  w.dataset.agent = row.id; w.dataset.part = "agent-row:" + (row.chat ? "chat" : "tool"); w.setAttribute("aria-selected", String(selected === row.id));
  w.style.paddingLeft = (row.depth * 18) + "px";
  // `data-whole`: what the page shows of the row when the pointer rests on it (#1364)
  var b = el("button", "main hov"); b.type = "button"; b.dataset.part = "row-main"; if (row.name !== row.id) b.dataset.whole = row.name + "\n" + row.id;
  var state = row.chat && row.state ? row.state : null;
  var g = glyph("", state ? state.kind : "");
  g.appendChild(rowFace(host, vm, row, filesId !== "" && row.id === filesId));
  g.dataset.part = "row-face";
  // ONE CLOCK for the animations: a rebuilt row carries on where every running spin is
  if (state && state.kind === "active") g.style.setProperty("--sd", animDelay(vm.clock.now(), 1100));
  if (state) { var bd = el("span", "badge " + state.kind, state.glyph); bd.dataset.part = "row-badge"; g.appendChild(bd); }
  b.appendChild(g);
  var two = el("span", "two"), line = el("span", "line");
  line.appendChild(el("span", "name" + (row.chat ? "" : " tool"), row.name));
  if (!row.chat && row.count) line.appendChild(el("small", "cnt", row.count));
  else if (!row.chat && row.tag) line.appendChild(el("small", "", kindOf(handlerOf(row)).word));
  // THE VIEW GROUPS' MARKS (#1099): a docked member's row carries the mark "in group"
  if (inGroup[row.id]) { var mark = el("small", "", "in group"); mark.title = "shown in " + inGroup[row.id]; mark.dataset.part = "in-group"; line.appendChild(mark); }
  if (row.folded && row.asksBelow > 0) line.appendChild(el("small", "asks", row.asksBelow + " asks"));
  two.appendChild(line);
  // under a chat's name: how it does, and its question or its latest line
  var said = state && state.kind === "ask" ? askedBy(vm.waiting.value, row.id) : row.line;
  if (state && (state.kind !== "idle" || said)) {
    var sub = el("span", "sub");
    if (state.kind !== "idle") { var wd = el("em", state.kind, state.label); wd.dataset.part = "row-word"; sub.appendChild(wd); }
    if (said) { var ln = el("span", "", said); ln.dataset.part = "row-line"; sub.appendChild(ln); }
    two.appendChild(sub);
  }
  b.appendChild(two);
  b.addEventListener("click", function () { vm.select(row.id); });
  w.appendChild(b);
  w.appendChild(foldButton(row, row.foldable, row.folded, function () { vm.fold(row.id); }));
  moves("agent " + row.id, w, { state: row.state ? row.state.kind : "", open: row.foldable ? !row.folded : undefined });
  return w;
}
function fileRow(vm, row, base, body, moves) {
  var selPath = vm.selPath.value;
  var w = el("div", "r f" + (row.dir ? " d" : "") + (selPath === row.path ? " sel" : ""));
  w.setAttribute("role", "treeitem"); w.dataset.path = row.path;
  w.dataset.part = "file:" + row.path; w.setAttribute("aria-selected", String(selPath === row.path));
  w.style.paddingLeft = (row.depth * 14) + "px";
  for (var d = base + 1; d <= row.depth; d++) { var gd = el("span", "gd"); gd.style.left = (d * 14 - 1) + "px"; w.appendChild(gd); }
  w.appendChild(foldButton(row, row.dir, !row.open, function () { vm.toggleDir(row.path); }));
  moves("file " + row.path, w, { open: row.dir ? row.open : undefined });
  var b = el("button", "main hov"); b.type = "button"; b.dataset.part = "row-main"; if (row.path !== row.name) b.dataset.whole = row.path;
  b.appendChild(glyph(row.dir ? FOLDER : FILE));
  b.appendChild(el("span", "name", row.name));
  b.addEventListener("click", function () { if (row.dir) vm.toggleDir(row.path); else vm.openOnCanvas(row.path, false); });
  w.appendChild(b);
  var go = el("button", "go hov", "↗"); go.type = "button"; go.dataset.part = "row-open"; go.title = "Open " + row.name + " on the canvas"; go.setAttribute("aria-label", "Open " + row.name + " on the canvas");
  go.addEventListener("click", function (e) { e.stopPropagation(); vm.openOnCanvas(row.path, row.dir); });
  w.appendChild(go);
  // a drag out of the panel onto the canvas: the same "open on the canvas" message (the frame cannot
  // see the drop point; the host places it as its own open does); one that ended past the panel's
  // edges left it
  w.draggable = true;
  w.addEventListener("dragstart", function (e) { try { e.dataTransfer.setData("text/plain", row.path); } catch (x) {} });
  w.addEventListener("dragend", function (e) {
    var r = body ? body.getBoundingClientRect() : null;
    if (r && (e.clientX < r.left || e.clientY < r.top || e.clientX > r.right || e.clientY > r.bottom)) vm.openOnCanvas(row.path, row.dir);
  });
  return w;
}
function projectRow(vm, row, moves) {
  var w = el("div", "r f d");
  w.setAttribute("role", "treeitem"); w.style.paddingLeft = (row.depth * 14) + "px";
  w.appendChild(foldButton(row, true, !row.open, function () { vm.setFiles(!vm.filesOn.peek()); }));
  moves("project", w, { open: row.open });
  var b = el("button", "main hov"); b.type = "button"; b.dataset.whole = vm.filesRoot.value;
  b.appendChild(glyph(FOLDER));
  b.appendChild(el("span", "name", row.name));
  b.addEventListener("click", function () { vm.setFiles(!vm.filesOn.peek()); });
  w.appendChild(b);
  return w;
}
// A CHANGE DRAWS THE ROWS IT CHANGED, and no other (#1522): a row that shows what it showed stays the element it is, with
// its place, its motion, the focus and a drag on it. `rows`: the list's rows in their order, null for no list, each
// {key, of, make, stays}: `of` is ALL that its drawing reads (what is left out there is drawn late), `make(moves)` its new
// element, `stays()` what a row that stays is told.
var drawn = new WeakMap();
function same(a, b) { return a.length === b.length && a.every(function (x, i) { return x === b[i]; }); }
function drawRows(box, host, vm, rows) {
  var last = drawn.get(host) || [], had = new Map(), now = [];
  last.forEach(function (d) { had.set(d.key, d); });
  function kept(r) { var d = had.get(r.key); return d && same(d.of, r.of) ? d : null; }
  function build() {
    var moves = rows && motions(host, vm);
    now = (rows || []).map(function (r) {
      var d = kept(r);
      if (!d) return { key: r.key, of: r.of, w: r.make(moves) };
      moves(r.key, d.w, null, true);
      if (r.stays) r.stays();
      return d;
    });
    var here = new Set(now), moved = new Set(), i = 0;
    last.forEach(function (d) { if (!here.has(d)) d.w.remove(); });
    var stay = last.filter(function (d) { return here.has(d); }), old = new Set(stay);
    now.forEach(function (d) {
      while (i < stay.length && moved.has(stay[i])) i++;
      if (stay[i] === d) { i++; return; }
      if (old.has(d)) moved.add(d);
      host.insertBefore(d.w, i < stay.length ? stay[i].w : null);
    });
  }
  var as = (rows || []).length === last.length && (rows || []).every(function (r, i) { return last[i].key === r.key && kept(r) !== null; });
  if (as) build(); else rebuilt(box, build);
  drawn.set(host, now);
}
function agentDraw(host, vm, row) {
  var files = vm.filesId.value !== "" && row.id === vm.filesId.value;
  var asks = row.state && row.state.kind === "ask" ? askedBy(vm.waiting.value, row.id) : "";
  return {
    key: "agent " + row.id,
    of: [JSON.stringify(row), vm.selected.value === row.id, files, vm.inGroup.value[row.id], asks],
    make: function (moves) { return agentRow(host, vm, row, moves); },
    // its robot is told how the chat does at every drawing: one that was out of the page comes again
    stays: row.chat ? function () { rowFace(host, vm, row, files); } : null
  };
}
function fileDraw(vm, row, base, body) {
  return {
    key: "file " + row.path,
    of: [row.name, row.dir, row.open, row.depth, base, vm.selPath.value === row.path],
    make: function (moves) { return fileRow(vm, row, base, body, moves); }
  };
}
function projectDraw(vm, row) {
  return { key: "project", of: [row.name, row.open, row.depth, vm.filesRoot.value], make: function (moves) { return projectRow(vm, row, moves); } };
}
function noteDraw() { return { key: "note", of: [], make: function () { return el("div", "note", "reading the files…"); } }; }
function treeDraws(host, vm, body) {
  if (!vm.tree.value) return null;
  var filesId = vm.filesId.value, base = 0;
  var rows = vm.rows.value.map(function (row) {
    if (row.kind === "file") return fileDraw(vm, row, base, body);
    if (filesId !== "" && row.id === filesId) base = row.depth;
    return agentDraw(host, vm, row);
  });
  return vm.treeNote.value ? rows.concat(noteDraw()) : rows;
}
function pinDraws(host, vm, body) {
  if (vm.pins.value.length === 0) return null;
  var rows = vm.pins.value.map(function (row) {
    return row.kind === "file" ? fileDraw(vm, row, 1, body) : row.kind === "project" ? projectDraw(vm, row) : agentDraw(host, vm, row);
  });
  return vm.pinsNote.value ? rows.concat(noteDraw()) : rows;
}

/** The view: the shadow root `root` (its MARKUP in place) drawn from `vm`; `body` is the panel a drag
 *  leaves. Its handlers call the view-model's commands. */
export function render(root, vm, body) {
  if (vm.held.value) return;
  var $ = function (id) { return root.getElementById(id); };
  var err = $("err"), msg = vm.error.value;
  err.hidden = !msg; err.textContent = msg;
  waitRows($("wait"), vm);
  var tree = $("tree");
  drawRows(tree.parentNode, tree, vm, treeDraws(tree, vm, body));
  var pins = $("pins"), pinned = pinDraws(pins, vm, body);
  pins.hidden = pinned === null;
  drawRows(pins, pins, vm, pinned);
  $("sw").setAttribute("aria-checked", String(vm.filesOn.value));
  $("full").setAttribute("aria-checked", String(vm.full.value));
}

// A PRESS KEEPS ITS ROW: a drawing makes a row that changed anew, and a click is given to none when the row it went down on is
// gone by the time it comes up. From the press on `body` to its release anywhere in `win` the list stays as it is; what
// changed meanwhile is drawn right after the click. Returns what takes the listeners off.
export function holdPressed(body, vm, win) {
  var down = function (e) { if (e.button === 0) vm.held.value = true; };
  // the click comes in the same step as the release: the drawing is put after it
  // (the window's own `blur`: a control that loses the focus to the press sends one through it too)
  var up = function (e) { if (vm.held.peek() && (e.type !== "blur" || e.target === win)) win.setTimeout(function () { vm.held.value = false; }, 0); };
  var ends = ["pointerup", "pointercancel", "contextmenu", "blur"];
  body.addEventListener("pointerdown", down);
  ends.forEach(function (k) { win.addEventListener(k, up, true); });
  return function () {
    body.removeEventListener("pointerdown", down);
    ends.forEach(function (k) { win.removeEventListener(k, up, true); });
  };
}

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = (typeof ctx.page.skin === "string" ? ctx.page.skin + "\n" : "") + FACE_CSS + STYLE;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = MARKUP;
  var vm = new AgentsVM({ agent: ctx.agent, bus: ctx.bus, id: ctx.id, page: ctx.page });
  var $ = function (id) { return ctx.root.getElementById(id); };
  $("sw").addEventListener("click", function () { $("sw").classList.add("moved"); vm.setFiles(!vm.filesOn.peek()); });
  $("full").addEventListener("click", function () { $("full").classList.add("moved"); vm.toggleFull(); });
  // a motion that has played is taken off: a list hidden and shown again would play it again
  ctx.body.addEventListener("animationend", function (e) {
    var w = Object.prototype.hasOwnProperty.call(MOVES, e.animationName) && e.target.closest("." + e.animationName);
    if (w) w.classList.remove(e.animationName);
  });
  $("filter").addEventListener("input", function () { vm.setFilter($("filter").value); });
  var off = view(ctx.root, vm, function (root, m) { render(root, m, ctx.body); });
  var free = holdPressed(ctx.body, vm, window);
  // UNMOUNT: the events, the bus, the holders' watches and the clock go with the frame
  return function () { free(); off(); vm.dispose(); };
}
