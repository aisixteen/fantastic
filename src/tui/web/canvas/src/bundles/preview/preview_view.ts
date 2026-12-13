import { crumbs, kindOf, metaOf, noViewHandler } from "./header_model.ts";
import { WatchHub, agentBridge, agentChanges } from "../files/file_bridge.ts";
import { ensureRoster, filesDeps, getRoster, onRender, onSelection, selection, showing } from "../files/files_deps.ts";
import type { Mounted } from "../files/files_deps.ts";
import type { RendererCtx, ServiceOptions, Unmount } from "../../client/renderers.ts";
import { extOf, HIGHLIGHT_MAX, human, PAGE_LINES } from "./preview_model.ts";
import { langOf, tokens } from "./highlight.ts";
import { dirOf, parseMarkdown, renderMarkdown } from "./markdown.ts";
import { PreviewController } from "./preview_controller.ts";
import type { PreviewMeta } from "./preview_controller.ts";
import { ensurePreviewStyle } from "./styles.ts";

// THE PREVIEWER as a page service (`ctx.page.preview(ctx, o)`, waves §7): a file
// agent's renderer (`file_bridge.tools`, `view: file`) gets a file or the live agent
// drawn in its shadow root. It follows the file tree's selection or is pinned to
// one path, shows text highlighted (and live from disk) and Markdown rendered. It is
// READ ONLY: images and PDFs are shown as their card, a large file a page of lines
// at a time. Every read and watch is the renderer's own agent's `web_call`. `preview_controller.ts` holds the
// state; this draws it.
//
//   o.pinned    the path it shows (absent: it follows the file tree's selection)
//   o.state     a {follow, pinned, mode, path} to bring back
//   o.persist   called with that state whenever it changes (the renderer keeps it)

const KIND: Record<string, string> = { kw: "kw", str: "str", com: "com", num: "num", type: "type", punct: "punct" };

/** Highlighted source as nodes: spans of the token classes, the text exactly as given. */
function highlighted(src: string, name: string, into: HTMLElement): void {
  const toks = tokens(src, langOf(name));
  const frag = document.createDocumentFragment();
  for (const t of toks) {
    const k = KIND[t.k];
    if (k === undefined) {
      frag.appendChild(document.createTextNode(t.t));
    } else {
      const s = document.createElement("span");
      s.className = `tk-${k}`;
      s.textContent = t.t;
      frag.appendChild(s);
    }
  }
  // a final newline keeps the last (empty) line's height
  frag.appendChild(document.createTextNode("\n"));
  into.replaceChildren(frag);
}

const gutterOf = (text: string): string => Array.from({ length: text.split("\n").length }, (_, i) => String(i + 1)).join("\n");

/** The parts the preview draws (`data-part`, #921): the text of the file it shows. */
export const PARTS = ["preview-code"] as const;

export function mountPreview(ctx: RendererCtx, o: ServiceOptions = {}): Unmount {
    const d = filesDeps("preview_view");
    ensurePreviewStyle(ctx.body);
    const bridge = agentBridge(ctx.agent);
    ensureRoster();
    const saved = (o["state"] ?? {}) as Partial<PreviewMeta>;
    const pinnedPath = typeof o["pinned"] === "string" ? o["pinned"] : saved.pinned;
    const persist = typeof o["persist"] === "function" ? (o["persist"] as (m: PreviewMeta) => void) : () => {};
    const ctl = new PreviewController({
      bridge,
      hub: new WatchHub(bridge, agentChanges(ctx.agent)),
      selfId: ctx.id,
      persist,
      selection,
    });
    ctl.restore({ ...saved, ...(typeof pinnedPath === "string" ? { pinned: pinnedPath } : {}) });

    const el = document.createElement("div");
    el.className = "preview-view";
    el.innerHTML = `<div class="pv-bar"><span class="pv-title"></span><span class="pv-kind"></span></div><div class="pv-head"><span class="pv-glyph" aria-hidden="true"></span><h1 class="pv-name"></h1><span class="pv-meta"></span></div><div class="pv-note" role="status" hidden></div><div class="pv-body"></div>`;
    ctx.body.appendChild(el);
    const bar = el.querySelector(".pv-bar") as HTMLElement;
    const title = el.querySelector(".pv-title") as HTMLElement;
    const kind = el.querySelector(".pv-kind") as HTMLElement;
    const head = el.querySelector(".pv-head") as HTMLElement;
    const glyph = el.querySelector(".pv-glyph") as HTMLElement;
    const nameEl = el.querySelector(".pv-name") as HTMLElement;
    const metaEl = el.querySelector(".pv-meta") as HTMLElement;
    const note = el.querySelector(".pv-note") as HTMLElement;
    const body = el.querySelector(".pv-body") as HTMLElement;

    let localNote: string | null = null;
    let agentHandle: Mounted | null = null;
    let bodyKey = "";

    const button = (parent: HTMLElement, text: string, title_: string, onClick: () => void, cls = ""): HTMLButtonElement => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = `pv-chip ${cls}`.trim();
      b.textContent = text;
      b.title = title_;
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        onClick();
      });
      parent.appendChild(b);
      return b;
    };

    const freeBody = (): void => {
      agentHandle?.unmount();
      agentHandle = null;
    };

    // ─── the bar ──────────────────────────────────────────────────────────
    const drawBar = (): void => {
      const live = ctl.isLive() && !ctl.gone;
      const agentView = ctl.content.k === "agent";
      const parts = agentView ? [ctl.agent ?? ""] : crumbs(ctl.path);
      title.textContent = parts.length === 0 ? "nothing selected" : parts.join(" / ");
      title.title = ctl.path ?? "";
      const kindName = kindOf(ctl.mode, agentView);
      kind.hidden = parts.length === 0;
      kind.textContent = kindName;
      head.hidden = parts.length === 0;
      glyph.textContent = kindName === "folder" ? "📁" : kindName === "agent" ? "◇" : "▤";
      nameEl.textContent = agentView ? (ctl.agent ?? "") : ctl.path === "" ? "project" : ctl.name();
      metaEl.textContent = agentView ? "" : metaOf({ name: ctl.name(), ...(ctl.size > 0 ? { size: ctl.size } : {}), ...(ctl.content.k === "text" ? { text: ctl.text } : {}) });
      if (live) {
        const s = document.createElement("span");
        s.className = "pv-live";
        s.textContent = " · live";
        title.appendChild(s);
      }
      for (const c of [...bar.querySelectorAll(".pv-chip")]) c.remove();
      const agentOnly = ctl.path === null && ctl.agent !== null;
      if (ctl.isAgent && !agentOnly) {
        button(bar, ctl.content.k === "agent" ? "⇄ agent" : "⇄ file", ctl.content.k === "agent" ? "show the agent's files" : "show the live agent", () => void ctl.setFileMode(ctl.fileMode === "agent" ? "file" : "agent").then(() => say(null)));
      }
      const pinned = "pinned" in ctl.binding;
      button(
        bar,
        "Pin",
        pinned ? "pinned: click to follow the tree again" : "pin this preview to what it shows",
        () => {
          if (pinned) void ctl.unpin();
          else if (ctl.path !== null) void ctl.pin(ctl.path);
          else say("nothing to pin: select a file first");
        },
        pinned ? "active" : "",
      );
      if (ctl.mode === "markdown" && ctl.content.k === "text") {
        button(bar, "Source", "show the Markdown source", () => ctl.setSource(!ctl.source), ctl.source ? "active" : "");
      }
    };
    const say = (m: string | null): void => {
      localNote = m;
      drawNotes();
    };
    const drawNotes = (): void => {
      const n = ctl.notice ?? localNote;
      note.hidden = n === null || n === "";
      note.textContent = n ?? "";
    };

    // ─── the body ─────────────────────────────────────────────────────────
    const message = (cls: string, text: string): void => {
      const p = document.createElement("div");
      p.className = cls;
      p.textContent = text;
      body.replaceChildren(p);
    };

    const textBody = (): void => {
      const text = ctl.text;
      const name = ctl.name();
      const big = text.length > HIGHLIGHT_MAX;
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
      const paint = (src: string): void => {
        gutter.textContent = gutterOf(src);
        if (big) code.textContent = `${src}\n`;
        else highlighted(src, name, code);
      };
      paint(text);
      if (big) say("a large file: shown without highlighting");
      body.replaceChildren(scroll);
    };

    const markdownBody = (): void => {
      const ast = parseMarkdown(ctl.text);
      const dir = dirOf(ctl.path ?? "");
      const view = renderMarkdown(ast, document, {
        dir,
        open: (p) => void ctl.pin(p),
        // the canvas reads text only: an image is not fetched, its alt says so
        image: (img) => {
          img.alt = `${img.alt} (not shown: the canvas reads files as text)`;
        },
      });
      body.replaceChildren(view);
    };

    const dirBody = (entries: Array<{ name: string; type: string; size?: number }>): void => {
      const wrap = document.createElement("div");
      wrap.className = "pv-dir";
      const sorted = [...entries].sort((a, b) => (a.type === b.type ? a.name.localeCompare(b.name) : a.type === "dir" ? -1 : 1));
      if (sorted.length === 0) message("pv-empty", "This folder is empty.");
      for (const e of sorted) {
        const row = document.createElement("div");
        row.className = "e";
        const n = document.createElement("span");
        n.className = "n";
        n.textContent = `${e.type === "dir" ? "📁" : "⋯"} ${e.name}`;
        const s = document.createElement("span");
        s.className = "s";
        s.textContent = e.type === "dir" ? "" : human(e.size ?? -1);
        row.append(n, s);
        wrap.appendChild(row);
      }
      if (sorted.length > 0) body.replaceChildren(wrap);
    };

    const card = (lines: string[]): void => {
      const c = document.createElement("div");
      c.className = "pv-card";
      lines.forEach((l, i) => {
        const p = document.createElement("div");
        if (i === 0) p.className = "big";
        p.textContent = l;
        c.appendChild(p);
      });
      body.replaceChildren(c);
    };

    const drawBody = (): void => {
      freeBody();
      localNote = null;
      const c = ctl.content;
      switch (c.k) {
        case "none":
          return message("pv-empty", "Select a file or an agent in the tree.");
        case "error":
          return message("pv-error", c.error);
        case "deleted":
          return card([`${ctl.name()} was deleted on disk`, "it shows again if it comes back"]);
        case "dir":
          return dirBody(c.entries);
        case "text":
          return ctl.mode === "markdown" && !ctl.source ? markdownBody() : textBody();
        case "binary":
          return card([ctl.name(), `${extOf(ctl.name()) || "no extension"} · ${human(c.size)}`, "binary: no content is shown"]);
        case "large": {
          const pages = Math.max(1, Math.ceil(c.total / PAGE_LINES));
          const pager = document.createElement("div");
          pager.className = "pv-pager";
          button(pager, "‹ prev", `the previous ${PAGE_LINES} lines`, () => void ctl.page(c.page - 1), c.page === 0 ? "off" : "");
          const lbl = document.createElement("span");
          lbl.textContent = `page ${c.page + 1}/${pages} · ${c.total} lines · ${human(ctl.size)} · read only`;
          button(pager, "next ›", `the next ${PAGE_LINES} lines`, () => void ctl.page(c.page + 1), c.page + 1 >= pages ? "off" : "");
          pager.insertBefore(lbl, pager.lastChild);
          const scroll = document.createElement("div");
          scroll.className = "pv-scroll";
          scroll.style.gridTemplateColumns = "1fr";
          const pre = document.createElement("pre");
          pre.className = "pv-code";
          pre.dataset["part"] = "preview-code";
          pre.textContent = c.text;
          scroll.appendChild(pre);
          body.replaceChildren(pager, scroll);
          return;
        }
        case "agent": {
          const mine = ctl.agent;
          // a switch back to a file is loading: the agent is already let go
          if (mine === null) return;
          const host = document.createElement("div");
          host.className = "pv-agent";
          body.replaceChildren(host);
          // the preview moved on while it mounted
          const moved = () => ctl.content.k !== "agent" || ctl.agent !== mine || !host.isConnected;
          void d.mountAgentView(mine, host, `${ctx.id}:${mine}`).then(
            (h) => {
              if (moved()) h.unmount();
              else agentHandle = h;
            },
            (err: Error) => {
              if (moved()) return;
              const handler = noViewHandler(err.message);
              if (handler === null) {
                message("pv-error", `agent ${mine}: ${err.message}`);
                return;
              }
              // an agent with no view of its own: its name card
              const card = document.createElement("div");
              card.className = "pv-card";
              const line = document.createElement("div");
              line.className = "big";
              const info = getRoster()?.byId.get(mine);
              line.textContent = info !== undefined && info.displayName !== "" ? info.displayName : mine;
              const tag = document.createElement("span");
              tag.className = "pv-chip";
              tag.textContent = handler.replace(/\.tools$/, "");
              line.append(" ", tag);
              const sub = document.createElement("div");
              sub.textContent = "This agent has no view of its own.";
              card.append(line, sub);
              host.replaceChildren(card);
            },
          );
          return;
        }
      }
    };

    /** What decides whether the body is drawn again: the shown thing. */
    const keyOf = (): string => {
      const c = ctl.content;
      const sub = c.k === "text" ? `${ctl.version}:${ctl.source}` : c.k === "large" ? `${c.page}:${c.total}` : c.k === "dir" ? c.entries.map((e) => e.name + e.size).join("|") : c.k === "agent" ? c.agent : c.k === "error" ? c.error : "";
      return `${ctl.path}:${ctl.mode}:${c.k}:${sub}`;
    };

    const draw = (): void => {
      drawBar();
      drawNotes();
      const key = keyOf();
      if (key !== bodyKey) {
        bodyKey = key;
        drawBody();
      }
    };

    ctl.onChange(draw);
    const offRender = onRender(draw);
    const offSel = onSelection(() => {
      if ("follow" in ctl.binding) void ctl.refresh();
    });
    draw();
    void ctl.refresh();
    // the debug page hook's `open_files` (#922): debug builds only
    const offShown = FANTASTIC_DEBUG ? showing(ctx.id, () => ({ cell: ctx.id, path: ctl.path, follow: "follow" in ctl.binding })) : () => {};

    return () => {
      offShown();
      offSel();
      offRender();
      ctl.dispose();
      freeBody();
      el.remove();
    };
}
