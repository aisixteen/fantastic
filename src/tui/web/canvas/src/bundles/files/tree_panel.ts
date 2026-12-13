import type { FileBridge, WatchHub } from "./file_bridge.ts";
import { FilesController } from "./files_controller.ts";
import type { FilesState } from "./files_controller.ts";
import { allHidden, ensureRoster, filesDeps, getRoster, onRender, rootOf, select } from "./files_deps.ts";
import type { Rec } from "./files_deps.ts";
import { DRAG_MIME, encodeDrag, rangeOf, toggled } from "./drag.ts";
import type { DragItem } from "./drag.ts";
import { inRoot, norm } from "./paths.ts";
import { ensureFilesStyle } from "./styles.ts";
import { activationOf, agentRowInput, agentsGroupOf, decoOf, dragItemOf, hostLabelOf, newBadgeOf, rowView, treeRowInput } from "./tree_view.ts";
import type { Deco, RowInput } from "./tree_view.ts";
import { isFocusClick } from "../canvas/viewer.ts";

// THE FILE TREE'S PANEL: the drawing, the marks, the drag source and the keys of
// the project's folder, live. The page's file tree service (`files_view.ts`) mounts it; a row
// drags onto the canvas (#148). `files_controller.ts` holds the state.

/** What a panel needs from its host: its file agent, the id its watches are held under, where it draws, and how it keeps its state. */
export interface TreePanelOptions {
  /** the file agent's calls (`list`, `watch_path`, …) */
  bridge: FileBridge;
  /** the page's watches of that agent */
  hub: WatchHub;
  /** the id the watches are held under */
  selfId: string;
  /** the folder the tree starts at ("" the project) */
  root: string;
  /** the element the panel is appended to */
  mount: HTMLElement;
  /** keep the state (a reload restores the tree) */
  persist(s: FilesState): void;
}

export interface TreePanel {
  /** the panel's element: the head, the filter, the notes and the rows */
  readonly el: HTMLElement;
  /** show a line on the panel (a refusal the host has to say) */
  say(text: string): void;
  /** open the root, then bring back what the state remembered */
  start(saved: Partial<FilesState>): Promise<void>;
  /** teardown: the watches end, the controller goes, the element leaves the page */
  dispose(): void;
}

/** The parts the tree draws (`data-part`, #921): the view, its filter and list, a row per path (`tree-row:<path>`; an agent's row also carries `data-agent`), a row's twisty and glyph. A row's flags (`cur`, `marked`, `hidden`, ...) are in `data-flags`. */
export const PARTS = ["tree-view", "tree-filter", "tree-list", "tree-row:", "tree-twisty", "tree-glyph"] as const;

export function mountTreePanel(o: TreePanelOptions): TreePanel {
  const d = filesDeps("tree_panel");
  ensureFilesStyle(o.mount);
  const bridge = o.bridge;
  ensureRoster();
  const root = o.root;
  const el = document.createElement("div");
  el.className = "side files-view";
  el.dataset["part"] = "tree-view";
  el.innerHTML =
    `<div class="ft-head"><span class="ft-kernel host"></span><span class="ft-new" hidden></span>` +
    `<input class="ft-filter" data-part="tree-filter" placeholder="filter loaded" spellcheck="false" aria-label="filter the loaded tree"></div>` +
    `<div class="ft-note" role="status" hidden></div>` +
    `<ul class="ft-tree" data-part="tree-list" tabindex="0" role="tree"></ul>`;
  o.mount.appendChild(el);
  const note = el.querySelector(".ft-note") as HTMLElement;
  const list = el.querySelector(".ft-tree") as HTMLElement;
  const filter = el.querySelector(".ft-filter") as HTMLInputElement;
  const hostLabel = el.querySelector(".ft-kernel.host") as HTMLElement;
  const newBadge = el.querySelector(".ft-new") as HTMLElement;

  const ctl = new FilesController({
    bridge,
    hub: o.hub,
    selfId: o.selfId,
    persist: (s) => o.persist(s),
    publish: (s) => select(s, o.selfId),
    root,
  });

  // THE MARKED ROWS (#134, #135): several rows at once, by Shift (a range) or ⌘/Ctrl
  // (a toggle). A drag takes the marked rows, or the one it starts on.
  let marks: string[] = [];
  let anchor: string | null = null;
  let hostRecs = new Map<string, Rec>();
  /** what the page knows of an agent, for its row (`tree_view.ts`) */
  const deco = (id: string): Deco => {
    const cells = d.cellsFor(id);
    return decoOf({
      id,
      rec: hostRecs.get(id),
      info: getRoster()?.byId.get(id),
      cells,
      hidden: allHidden(cells, d.isHidden),
      viewed: d.viewed() === id,
      fresh: d.fresh(id),
    });
  };

  /** What a plain activation of an agent's row does (`tree_view.ts` decides it). */
  const activate = (a: Deco): void => {
    const act = activationOf(a, d.cellsFor(a.id));
    if (act === null) return;
    if ("view" in act) d.view(act.view, false);
    else d.open(act.open);
  };

  /** A row, bound from its display state: the DOM is only set here. */
  const row = (r: RowInput): HTMLElement => {
    const v = rowView(r, { selected: ctl.model.selected, cursor: ctl.model.cursor, marks, mac: d.mac });
    const li = document.createElement("li");
    li.setAttribute("role", "treeitem");
    li.className = ["ft-row", ...v.classes].join(" ");
    li.dataset["key"] = v.key;
    li.dataset["part"] = v.part;
    li.dataset["flags"] = v.flags;
    if (v.path !== null) li.dataset["path"] = v.path;
    if (v.agent !== null) li.dataset["agent"] = v.agent;
    if (v.kind !== null) li.dataset["kind"] = v.kind;
    li.draggable = v.draggable;
    if (v.expanded !== null) li.setAttribute("aria-expanded", String(v.expanded));
    li.style.paddingLeft = `${v.paddingLeft}px`;
    li.innerHTML = `<span class="tw"></span><span class="gl"></span><span class="nm"></span><span class="ct"></span><span class="st"></span>`;
    (li.children[0] as HTMLElement).textContent = v.twisty;
    (li.children[0] as HTMLElement).dataset["part"] = "tree-twisty";
    (li.children[1] as HTMLElement).textContent = v.glyph;
    (li.children[1] as HTMLElement).dataset["part"] = "tree-glyph";
    const nm = li.children[2] as HTMLElement;
    nm.textContent = v.name;
    if (v.idSuffix !== null) {
      const id = document.createElement("span");
      id.className = "id";
      id.textContent = v.idSuffix;
      nm.appendChild(id);
    }
    (li.children[3] as HTMLElement).textContent = v.count;
    (li.children[4] as HTMLElement).textContent = v.status;
    for (const [cls, glyph, title] of [["go", "↗", v.go], ["del", "⌫", v.del]] as const) {
      if (title === null) continue;
      const b = document.createElement("span");
      b.className = cls;
      b.textContent = glyph;
      b.title = title;
      li.appendChild(b);
    }
    li.title = v.title;
    return li;
  };

  const draw = (): void => {
    const hosts = d.hostRecords();
    hostRecs = new Map(hosts.map((r) => [String(r["id"]), r]));
    const out: HTMLElement[] = [];
    for (const r of ctl.model.rows(filter.value)) out.push(row(treeRowInput(r, ctl.model.nodes.get(r.path)!)));
    // THE CANVAS'S AGENTS: what it reflects of itself, and the cells it holds
    const roster = getRoster();
    const group = agentsGroupOf(root, roster === null ? null : { done: roster.done, error: roster.error, ids: [...roster.byId.keys()] }, [...hostRecs.keys()], filter.value);
    if (group !== null) {
      const g = document.createElement("li");
      g.className = "ft-group";
      g.textContent = "◆ agents";
      if (group.title !== null) g.title = group.title;
      out.push(g);
      for (const id of group.ids) out.push(row(agentRowInput(deco(id))));
    }
    list.replaceChildren(...out);
    hostLabel.textContent = hostLabelOf(hosts.length > 0 ? rootOf(hosts) : null);
    const badgeView = newBadgeOf(d.freshIds());
    newBadge.hidden = badgeView.hidden;
    newBadge.textContent = badgeView.text;
    list.querySelector(".ft-row.cur")?.scrollIntoView?.({ block: "nearest" });
  };
  ctl.onChange(draw);
  const offRender = onRender(draw);

  const rowOf = (e: Event): { li: HTMLElement; path: string | null; agent: string | undefined } | null => {
    const li = (e.target as Element).closest(".ft-row") as HTMLElement | null;
    if (li === null) return null;
    return { li, path: li.dataset["path"] ?? null, agent: li.dataset["agent"] };
  };
  const decoAt = (r: { agent: string | undefined }): Deco | null => (r.agent === undefined ? null : deco(r.agent));
  /** the rows as shown, by key (a Shift-click's range runs over them) */
  const visibleKeys = (): string[] => ctl.model.rows(filter.value).map((r) => r.path);
  /** the marks, drawn on the rows already on screen (no redraw: a drag's source must stay in the DOM) */
  const paintMarks = (): void => {
    for (const li of list.querySelectorAll<HTMLElement>(".ft-row")) {
      const on = marks.includes(li.dataset["key"] ?? "");
      li.classList.toggle("marked", on);
      // the row's flags (`data-flags`, what the driver reads) follow its class
      const flags = (li.dataset["flags"] ?? "").split(" ").filter((f) => f !== "" && f !== "marked");
      li.dataset["flags"] = (on ? [...flags, "marked"] : flags).join(" ");
    }
  };
  /** a drag source row as the item it drags (`tree_view.ts` `dragItemOf`) */
  const itemOf = (li: HTMLElement): DragItem | null => dragItemOf(li.dataset["kind"], li.dataset["path"], li.dataset["agent"]);

  list.addEventListener("click", (e) => {
    const t = e.target as Element;
    const r = rowOf(e);
    if (r === null) return;
    const a = decoAt(r);
    if (t.closest(".del") !== null && a !== null) return d.deleteAgent(a.id);
    if (t.closest(".go") !== null && a !== null) return activate(a);
    list.focus();
    if (r.path !== null && t.closest(".tw") !== null) {
      void ctl.toggle(r.path);
      return;
    }
    // Shift: the range from the anchor row; ⌘/Ctrl: this row in or out of the marks (#134, #135)
    const key = r.li.dataset["key"] ?? "";
    if (e.shiftKey && anchor !== null) {
      marks = rangeOf(visibleKeys(), anchor, key);
      return paintMarks();
    }
    if (isFocusClick(e, d.mac)) {
      marks = toggled(marks, key);
      anchor = key;
      return paintMarks();
    }
    marks = [key];
    anchor = key;
    paintMarks();
    if (r.path !== null) ctl.select(r.path);
    else if (a !== null) ctl.selectAgent(a.id);
  });
  // a drag takes the marked rows that can be dragged, or the row it starts on (#134, #135)
  list.addEventListener("dragstart", (e) => {
    const r = rowOf(e);
    if (r === null || !r.li.draggable) return e.preventDefault();
    const key = r.li.dataset["key"] ?? "";
    if (!marks.includes(key)) {
      marks = [key];
      anchor = key;
      paintMarks();
    }
    const items: DragItem[] = [];
    for (const li of list.querySelectorAll<HTMLElement>(".ft-row[draggable='true']")) {
      const it = itemOf(li);
      if (it !== null && marks.includes(li.dataset["key"] ?? "")) items.push(it);
    }
    if (items.length === 0 || e.dataTransfer === null) return e.preventDefault();
    e.dataTransfer.setData(DRAG_MIME, encodeDrag(items));
    e.dataTransfer.setData("text/plain", items.map((it) => (it.kind === "agent" ? it.id : it.path)).join("\n"));
    e.dataTransfer.effectAllowed = "copy";
  });
  list.addEventListener("dblclick", (e) => {
    const r = rowOf(e);
    if (r === null) return;
    const a = decoAt(r);
    if (a !== null) return activate(a);
    if (r.path !== null) void ctl.toggle(r.path);
  });

  list.addEventListener("keydown", (e) => {
    e.stopPropagation(); // the canvas's key guard: arrows are the tree's here
    const rows = ctl.model.rows(filter.value);
    const k = ctl.model.key(rows, ctl.model.cursor ?? ctl.model.selected, e.key, e.shiftKey);
    if (!["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Home", "End", "Enter"].includes(e.key)) return;
    e.preventDefault();
    ctl.setCursor(k.cursor);
    const fx = k.effect;
    if (fx === undefined) return;
    if (fx.kind === "expand") void ctl.expand(fx.path);
    else if (fx.kind === "collapse") void ctl.collapse(fx.path);
    else if (fx.kind === "select") ctl.select(fx.path);
    else {
      // Shift+Enter on a folder or file row: it is selected
      ctl.select(fx.path);
    }
  });
  // ↓ from the filter goes into the tree; Esc clears it
  filter.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Escape") {
      filter.value = "";
      draw();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      list.focus();
    }
  });
  filter.addEventListener("input", draw);
  newBadge.addEventListener("click", () => {
    const first = d.freshIds()[0];
    if (first !== undefined) list.querySelector(`.ft-row[data-agent="${first}"]`)?.scrollIntoView?.({ block: "nearest" });
  });

  draw();

  return {
    el,
    say(text: string): void {
      note.hidden = false;
      note.textContent = text;
    },
    start(saved: Partial<FilesState>): Promise<void> {
      return ctl.start(saved).then(draw);
    },
    dispose(): void {
      offRender();
      ctl.dispose();
      el.remove();
    },
  };
}
