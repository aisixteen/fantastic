import { FilesController } from "./files_controller.js";
import { allHidden, ensureRoster, filesDeps, getRoster, onRender, rootOf, select } from "./files_deps.js";
import { DRAG_MIME, encodeDrag } from "./drag.js";
import { clicked, dragStarted } from "./tree_marks.js";
import { inRoot, norm } from "./paths.js";
import { ensureFilesStyle } from "./styles.js";
import { activationOf, agentRowInput, flagsMarked, agentsGroupOf, decoOf, dragItemOf, hostLabelOf, newBadgeOf, rowView, treeRowInput } from "./tree_view.js";
import { isFocusClick } from "../canvas/viewer.js";

// THE FILE TREE'S PANEL: the drawing, the marks, the drag source and the keys of
// the project's folder, live. The page's file tree service (`files_view.js`) mounts it; a row
// drags onto the canvas (#148). `files_controller.js` holds the state.

/** The parts the tree draws (`data-part`, #921): the view, its filter and list, a row per path (`tree-row:<path>`; an agent's row also carries `data-agent`), a row's twisty and glyph. A row's flags (`cur`, `marked`, `hidden`, ...) are in `data-flags`. */
export const PARTS = ["tree-view", "tree-filter", "tree-list", "tree-row:", "tree-twisty", "tree-glyph"];

export function mountTreePanel(o) {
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
  const note = el.querySelector(".ft-note");
  const list = el.querySelector(".ft-tree");
  const filter = el.querySelector(".ft-filter");
  const hostLabel = el.querySelector(".ft-kernel.host");
  const newBadge = el.querySelector(".ft-new");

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
  let marks = [];
  let anchor = null;
  let hostRecs = new Map();
  /** what the page knows of an agent, for its row (`tree_view.js`) */
  const deco = (id) => {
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

  /** What a plain activation of an agent's row does (`tree_view.js` decides it). */
  const activate = (a) => {
    const act = activationOf(a, d.cellsFor(a.id));
    if (act === null) return;
    if ("view" in act) d.view(act.view, false);
    else d.open(act.open);
  };

  /** A row, bound from its display state: the DOM is only set here. */
  const row = (r) => {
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
    (li.children[0]).textContent = v.twisty;
    (li.children[0]).dataset["part"] = "tree-twisty";
    (li.children[1]).textContent = v.glyph;
    (li.children[1]).dataset["part"] = "tree-glyph";
    const nm = li.children[2];
    nm.textContent = v.name;
    if (v.idSuffix !== null) {
      const id = document.createElement("span");
      id.className = "id";
      id.textContent = v.idSuffix;
      nm.appendChild(id);
    }
    (li.children[3]).textContent = v.count;
    (li.children[4]).textContent = v.status;
    for (const [cls, glyph, title] of [["go", "↗", v.go], ["del", "⌫", v.del]]) {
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

  const draw = () => {
    const hosts = d.hostRecords();
    hostRecs = new Map(hosts.map((r) => [String(r["id"]), r]));
    const out = [];
    for (const r of ctl.model.rows(filter.value)) out.push(row(treeRowInput(r, ctl.model.nodes.get(r.path))));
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

  const rowOf = (e) => {
    const li = e.target.closest(".ft-row");
    if (li === null) return null;
    return { li, path: li.dataset["path"] ?? null, agent: li.dataset["agent"] };
  };
  const decoAt = (r) => (r.agent === undefined ? null : deco(r.agent));
  /** the rows as shown, by key (a Shift-click's range runs over them) */
  const visibleKeys = () => ctl.model.rows(filter.value).map((r) => r.path);
  /** the marks, drawn on the rows already on screen (no redraw: a drag's source must stay in the DOM) */
  const paintMarks = () => {
    for (const li of list.querySelectorAll(".ft-row")) {
      const on = marks.includes(li.dataset["key"] ?? "");
      li.classList.toggle("marked", on);
      // the row's flags (`data-flags`, what the driver reads) follow its class
      li.dataset["flags"] = flagsMarked(li.dataset["flags"], on);
    }
  };
  /** a drag source row as the item it drags (`tree_view.js` `dragItemOf`) */
  const itemOf = (li) => dragItemOf(li.dataset["kind"], li.dataset["path"], li.dataset["agent"]);

  list.addEventListener("click", (e) => {
    const t = e.target;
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
    const c = clicked({ marks, anchor }, key, visibleKeys(), { shift: e.shiftKey, focusClick: isFocusClick(e, d.mac) });
    marks = c.next.marks;
    anchor = c.next.anchor;
    paintMarks();
    if (c.effect === "none") return;
    if (r.path !== null) ctl.select(r.path);
    else if (a !== null) ctl.selectAgent(a.id);
  });
  // a drag takes the marked rows that can be dragged, or the row it starts on (#134, #135)
  list.addEventListener("dragstart", (e) => {
    const r = rowOf(e);
    if (r === null || !r.li.draggable) return e.preventDefault();
    const key = r.li.dataset["key"] ?? "";
    if (!marks.includes(key)) {
      ({ marks, anchor } = dragStarted({ marks, anchor }, key));
      paintMarks();
    }
    const items = [];
    for (const li of list.querySelectorAll(".ft-row[draggable='true']")) {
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
    say(text) {
      note.hidden = false;
      note.textContent = text;
    },
    start(saved) {
      return ctl.start(saved).then(draw);
    },
    dispose() {
      offRender();
      ctl.dispose();
      el.remove();
    },
  };
}
