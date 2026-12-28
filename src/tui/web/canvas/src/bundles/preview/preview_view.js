import { FANTASTIC_DEBUG } from "../../debug.js";
import { view } from "../../client/vm.js";
import { WatchHub, agentBridge, agentChanges } from "../files/file_bridge.js";
import { filesVM } from "../files/files_deps.js";
import { highlighted, langOf } from "../markdown/highlight.js";
import { renderMarkdown } from "../markdown/markdown.js";
import { human, imageStyle, scrollTopOf } from "./preview_model.js";
import { PreviewVM } from "./preview_vm.js";
import { ensurePreviewStyle } from "./styles.js";
import { onPinch, zoomAbout } from "./zoom.js";

// THE PREVIEWER as a page service (`ctx.page.preview(ctx, o)`, waves §7): a file
// agent's renderer (`file_bridge.tools`, `view: file`) gets a file or the live agent
// drawn in its shadow root. It follows the file tree's selection or is pinned to
// one path, shows text highlighted (and live from disk), Markdown rendered, a picture
// and a PDF drawn from their bytes, zoomed by a pinch (`zoom.js`). It is READ ONLY; a large file is shown a page of lines
// at a time. Every read and watch is a verb of the renderer's own agent. `preview_vm.js` holds the
// state (the ONE shared preview: the file renderer and the tree's selection reach it through
// `ctx.page.preview`); this draws it and calls its commands.
//
//   o.pinned    the path it shows (absent: it follows the file tree's selection)
//   o.state     a {follow, pinned, mode, path} to bring back
//   o.persist   called with that state whenever it changes (the renderer keeps it)

/** Highlighted source with a final newline, which keeps the last (empty) line's height. */
function highlightedFile(src, name, into) {
  into.replaceChildren();
  highlighted(src, langOf(name), document, into);
  into.appendChild(document.createTextNode("\n"));
}

const gutterOf = (text) => Array.from({ length: text.split("\n").length }, (_, i) => String(i + 1)).join("\n");

/** The parts the preview draws (`data-part`, #921): the text of the file it shows, a Markdown file drawn, and its Source chip. */
export const PARTS = ["preview-code", "preview-markdown", "preview.source", "preview.back", "preview.prev", "preview.next", "preview.pos"];

/** Draw `vm`'s bar, note and body into `h` (again on every change of a signal they read). */
function render(h, vm) {
  const bar = vm.header.value;
  h.title.textContent = bar.title;
  h.title.title = bar.hint;
  h.kind.hidden = bar.hidden;
  h.kind.textContent = bar.kind;
  h.head.hidden = bar.hidden;
  h.glyph.textContent = bar.glyph;
  h.nameEl.textContent = bar.name;
  h.metaEl.textContent = bar.meta;
  if (bar.live) {
    const s = document.createElement("span");
    s.className = "pv-live";
    s.textContent = " · live";
    h.title.appendChild(s);
  }
  for (const c of [...h.bar.querySelectorAll(".pv-chip, .pv-pos")]) c.remove();
  // THE OPENED FILE (#1374): Back first in the bar, then the previous and the next file of its card
  if (bar.nav !== null) {
    const nav = [part(chip(h.bar, "← Back", "back to what was shown before this file", () => vm.back()), "preview.back")];
    if (bar.nav.label !== "") {
      const pos = document.createElement("span");
      pos.className = "pv-pos";
      pos.dataset["part"] = "preview.pos";
      pos.textContent = bar.nav.label;
      nav.push(
        part(chip(h.bar, "‹", "the previous file", () => bar.nav.prev !== null && vm.openAmong(bar.nav.prev), bar.nav.prev === null ? "off" : ""), "preview.prev"),
        pos,
        part(chip(h.bar, "›", "the next file", () => bar.nav.next !== null && vm.openAmong(bar.nav.next), bar.nav.next === null ? "off" : ""), "preview.next"),
      );
    }
    h.bar.prepend(...nav);
  }
  if (bar.modeChip !== null) chip(h.bar, bar.modeChip.text, bar.modeChip.title, () => void vm.toggleMode());
  chip(h.bar, "Pin", bar.pinned ? "pinned: click to follow the tree again" : "pin this preview to what it shows", () => void vm.togglePin(), bar.pinned ? "active" : "");
  if (bar.sourceChip !== null) chip(h.bar, "Source", "show the Markdown source", () => vm.setSource(!bar.sourceChip.active), bar.sourceChip.active ? "active" : "").dataset["part"] = "preview.source";
  const n = vm.note.value;
  h.note.hidden = n === null || n === "";
  h.note.textContent = n ?? "";
  const b = vm.body.value;
  // a body already drawn for the same shown thing stays (the body model is made again only when it changes)
  if (h.drawn !== b) {
    h.drawn = b;
    h.free();
    drawBody(h, vm, b);
  }
  // the line the file was opened at (#1374), once for each time it was asked
  const at = vm.at.value;
  if (h.at !== at) {
    h.at = at;
    requestAnimationFrame(() => toRow(h.body, at));
  }
}

/** The row `at` of the text drawn in `body` scrolled to: a frame later, when the cell the file opened in has its place. */
function toRow(body, at) {
  const box = body.querySelector(".pv-scroll");
  const code = body.querySelector(".pv-code");
  if (box !== null && code !== null) box.scrollTop = scrollTopOf(at, code.offsetHeight, box.clientHeight);
}

function chip(parent, text, title, onClick, cls = "") {
  const b = document.createElement("button");
  b.type = "button";
  b.className = `pv-chip ${cls}`.trim();
  b.textContent = text;
  b.title = title;
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    onClick();
  });
  parent.appendChild(b);
  return b;
}

/** `el` as the part `name` (`data-part`). */
function part(el, name) {
  el.dataset["part"] = name;
  return el;
}

function message(body, cls, text) {
  const p = document.createElement("div");
  p.className = cls;
  p.textContent = text;
  body.replaceChildren(p);
}

function card(body, lines) {
  const c = document.createElement("div");
  c.className = "pv-card";
  lines.forEach((l, i) => {
    const p = document.createElement("div");
    if (i === 0) p.className = "big";
    p.textContent = l;
    c.appendChild(p);
  });
  body.replaceChildren(c);
}

function textBody(body, b) {
  const scroll = document.createElement("div");
  scroll.className = "pv-scroll";
  const gutter = document.createElement("pre");
  gutter.className = "pv-gutter";
  const stack = document.createElement("div");
  stack.className = "pv-stack";
  const code = document.createElement("pre");
  code.className = "pv-code";
  code.dataset["part"] = "preview-code";
  stack.appendChild(code);
  scroll.append(gutter, stack);
  gutter.textContent = gutterOf(b.text);
  if (b.big) code.textContent = `${b.text}\n`;
  else highlightedFile(b.text, b.name, code);
  body.replaceChildren(scroll);
}

function largeBody(body, vm, b) {
  const pager = document.createElement("div");
  pager.className = "pv-pager";
  const prev = chip(pager, "‹ prev", b.prev.title, () => void vm.page(b.prev.to), b.prev.off ? "off" : "");
  const lbl = document.createElement("span");
  lbl.textContent = b.label;
  const next = chip(pager, "next ›", b.next.title, () => void vm.page(b.next.to), b.next.off ? "off" : "");
  pager.replaceChildren(prev, lbl, next);
  const scroll = document.createElement("div");
  scroll.className = "pv-scroll";
  scroll.style.gridTemplateColumns = "1fr";
  const pre = document.createElement("pre");
  pre.className = "pv-code";
  pre.dataset["part"] = "preview-code";
  pre.textContent = b.text;
  scroll.appendChild(pre);
  body.replaceChildren(pager, scroll);
}

/** The scrolling box `cls` whose content a pinch zooms: `size(item, zoom)` sizes it. The box of the file drawn already
 *  stays when that file changed on disk, and its place with it. */
function zoomBox(h, vm, cls, size) {
  if (h.box?.isConnected && h.box.className === cls && h.boxPath === vm.path) return h.box;
  const box = document.createElement("div");
  box.className = cls;
  onPinch(box, (by, e) => zoomAbout(box, e, (item) => size(item, vm.zoomBy(by))));
  h.box = box;
  h.boxPath = vm.path;
  h.body.replaceChildren(box);
  return box;
}

/** `zoom` times the size the style fits it to (`imageStyle`). Its box is put back where it was scrolled: at the fitted size there is nothing to scroll. */
function imageSize(img, zoom) {
  const box = img.parentElement;
  const { scrollLeft, scrollTop } = box;
  img.style.cssText = "";
  img.style.cssText = imageStyle(img.offsetWidth, img.offsetHeight, zoom);
  box.scrollTo(scrollLeft, scrollTop);
}

/** The viewer a `sheet` holds, drawn `zoom` times as large. The sheet is never smaller than the pane: drawn smaller, the viewer has the room to fill it. */
function pdfSize(sheet, zoom) {
  sheet.style.cssText = zoom > 1 ? `width: ${100 * zoom}%; height: ${100 * zoom}%` : "";
  sheet.firstElementChild.style.cssText = zoom === 1 ? "" : `width: ${100 / zoom}%; height: ${100 / zoom}%; transform: scale(${zoom})`;
}

/** A picture, drawn by `<img>` (an svg's scripts do not run there). */
function imageBody(h, vm, b) {
  const box = zoomBox(h, vm, "pv-img", imageSize);
  const img = box.firstElementChild ?? box.appendChild(document.createElement("img"));
  img.alt = b.name;
  // the picture now in the file may be of another size
  img.onload = () => imageSize(img, vm.zoom);
  img.src = h.blobUrl(b.bytes, b.mime);
}

/** A PDF, drawn by the browser's own viewer. */
function pdfBody(h, vm, b) {
  const o = document.createElement("object");
  o.className = "pv-pdf";
  o.type = b.mime;
  o.data = h.blobUrl(b.bytes, b.mime);
  const none = document.createElement("div");
  none.className = "pv-card";
  none.textContent = `This browser cannot show the PDF inline (${human(b.bytes.length)}).`;
  o.appendChild(none);
  const sheet = document.createElement("div");
  sheet.className = "pv-sheet";
  sheet.appendChild(o);
  pdfSize(sheet, vm.zoom);
  zoomBox(h, vm, "pv-pages", pdfSize).replaceChildren(sheet);
}

function dirBody(body, b) {
  const wrap = document.createElement("div");
  wrap.className = "pv-dir";
  for (const r of b.rows) {
    const row = document.createElement("div");
    row.className = "e";
    const n = document.createElement("span");
    n.className = "n";
    n.textContent = r.name;
    const s = document.createElement("span");
    s.className = "s";
    s.textContent = r.size;
    row.append(n, s);
    wrap.appendChild(row);
  }
  body.replaceChildren(wrap);
}

/** The live agent in the body: mounted by the page; one with no view of its own shows its name card. */
function agentBody(h, vm, b, mountAgentView, id) {
  const host = document.createElement("div");
  host.className = "pv-agent";
  h.body.replaceChildren(host);
  // the preview moved on while it mounted
  const moved = () => !vm.showsAgent(b.agent) || !host.isConnected;
  void mountAgentView(b.agent, host, `${id}:${b.agent}`).then(
    (m) => (moved() ? m.unmount() : h.keep(m)),
    (err) => {
      if (moved()) return;
      const r = vm.noView(b.agent, err.message);
      if ("error" in r) return message(h.body, "pv-error", r.error);
      const c = document.createElement("div");
      c.className = "pv-card";
      const line = document.createElement("div");
      line.className = "big";
      const tag = document.createElement("span");
      tag.className = "pv-chip";
      tag.textContent = r.card.tag;
      line.textContent = r.card.name;
      line.append(" ", tag);
      const sub = document.createElement("div");
      sub.textContent = "This agent has no view of its own.";
      c.append(line, sub);
      host.replaceChildren(c);
    },
  );
}

/** A Markdown file, drawn, in the box it scrolls in. */
function markdownBody(vm, b) {
  const box = document.createElement("div");
  box.className = "pv-md";
  box.dataset["part"] = "preview-markdown";
  box.appendChild(
    renderMarkdown(b.ast, document, {
      dir: b.dir,
      open: (p) => void vm.pin(p),
      image: (img) => {
        img.alt = `${img.alt} (not shown: this view reads its own file only)`;
      },
    }),
  );
  return box;
}

function drawBody(h, vm, b) {
  switch (b.k) {
    case "message":
      return message(h.body, b.cls, b.text);
    case "card":
      return card(h.body, b.lines);
    case "dir":
      return dirBody(h.body, b);
    case "text":
      return textBody(h.body, b);
    case "image":
      return imageBody(h, vm, b);
    case "pdf":
      return pdfBody(h, vm, b);
    case "large":
      return largeBody(h.body, vm, b);
    case "agent":
      return agentBody(h, vm, b, h.mountAgentView, h.id);
    case "markdown":
      // a file view reads its own file only: a picture beside it is not fetched, its alt says so
      return h.body.replaceChildren(markdownBody(vm, b));
  }
}

export function mountPreview(ctx, o = {}) {
  const files = filesVM("preview_view");
  ensurePreviewStyle(ctx.body);
  files.ensureRoster();
  const bridge = agentBridge(ctx.agent);
  const saved = o["state"] ?? {};
  const pinnedPath = typeof o["pinned"] === "string" ? o["pinned"] : saved.pinned;
  const vm = new PreviewVM({
    bridge,
    hub: new WatchHub(bridge, agentChanges(ctx.agent), ctx.page.onReconnect),
    selfId: ctx.id,
    persist: typeof o["persist"] === "function" ? o["persist"] : () => {},
    files,
    state: { ...saved, ...(typeof pinnedPath === "string" ? { pinned: pinnedPath } : {}) },
  });

  const el = document.createElement("div");
  el.className = "preview-view";
  el.innerHTML = `<div class="pv-bar"><span class="pv-title"></span><span class="pv-kind"></span></div><div class="pv-head"><span class="pv-glyph" aria-hidden="true"></span><h1 class="pv-name"></h1><span class="pv-meta"></span></div><div class="pv-note" role="status" hidden></div><div class="pv-body"></div>`;
  ctx.body.appendChild(el);
  let agentHandle = null;
  let blobUrls = [];
  const h = {
    bar: el.querySelector(".pv-bar"),
    title: el.querySelector(".pv-title"),
    kind: el.querySelector(".pv-kind"),
    head: el.querySelector(".pv-head"),
    glyph: el.querySelector(".pv-glyph"),
    nameEl: el.querySelector(".pv-name"),
    metaEl: el.querySelector(".pv-meta"),
    note: el.querySelector(".pv-note"),
    body: el.querySelector(".pv-body"),
    drawn: null,
    at: null,
    box: null,
    boxPath: null,
    id: ctx.id,
    mountAgentView: files.need("preview_view").mountAgentView,
    keep: (m) => {
      agentHandle = m;
    },
    blobUrl: (bytes, type) => {
      const u = URL.createObjectURL(new Blob([bytes], { type }));
      blobUrls.push(u);
      return u;
    },
    free: () => {
      agentHandle?.unmount();
      agentHandle = null;
      for (const u of blobUrls) URL.revokeObjectURL(u);
      blobUrls = [];
    },
  };
  const offView = view(h, vm, render);
  // the debug page hook's `open_files` (#922): debug builds only
  const offShown = FANTASTIC_DEBUG ? files.showing(ctx.id, () => ({ cell: ctx.id, path: vm.path, follow: "follow" in vm.binding.value })) : () => {};
  return () => {
    offShown();
    offView();
    vm.dispose();
    h.free();
    el.remove();
  };
}
