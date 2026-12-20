import { effect, untracked, view } from "../../client/vm.js";
import { DRAG_MIME, encodeDrag } from "./drag.js";
import { ensureFilesStyle } from "./styles.js";
import { flagsMarked } from "./tree_view.js";
import { isFocusClick } from "../canvas/viewer.js";

// THE FILE TREE'S VIEW: the drawing, the drag source and the keys of the project's folder, live.
// The page's file tree service (`files_view.js`) mounts it over a `TreeVM` (`tree_vm.js`: the
// state, the marks, the clicks); a row drags onto the canvas (#148). It reads the view-model's
// signals and calls its commands, and keeps no state of its own.

/** The parts the tree draws (`data-part`, #921): the view, its filter and list, a row per path (`tree-row:<path>`; an agent's row also carries `data-agent`), a row's twisty and glyph. A row's flags (`cur`, `marked`, `hidden`, ...) are in `data-flags`. */
export const PARTS = ["tree-view", "tree-filter", "tree-list", "tree-row:", "tree-twisty", "tree-glyph"];

/** A row, bound from its display state: the DOM is only set here. */
function rowEl(v) {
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
  li.children[0].textContent = v.twisty;
  li.children[0].dataset["part"] = "tree-twisty";
  li.children[1].textContent = v.glyph;
  li.children[1].dataset["part"] = "tree-glyph";
  const nm = li.children[2];
  nm.textContent = v.name;
  if (v.idSuffix !== null) {
    const id = document.createElement("span");
    id.className = "id";
    id.textContent = v.idSuffix;
    nm.appendChild(id);
  }
  li.children[3].textContent = v.count;
  li.children[4].textContent = v.status;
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
}

/** Draw the tree from the view-model's outputs (again on every change of a signal it reads). */
function draw(h, vm) {
  // the marks paint on the rows already on screen (below): a drag's source must stay in the DOM
  const { rows, group } = vm.views(untracked(() => vm.marks.value));
  const out = rows.map(rowEl);
  if (group !== null) {
    const g = document.createElement("li");
    g.className = "ft-group";
    g.textContent = "◆ agents";
    if (group.title !== null) g.title = group.title;
    out.push(g, ...group.rows.map(rowEl));
  }
  h.list.replaceChildren(...out);
  const s = vm.shown.value;
  h.hostLabel.textContent = s.hostLabel;
  h.newBadge.hidden = s.badge.hidden;
  h.newBadge.textContent = s.badge.text;
  h.list.querySelector(".ft-row.cur")?.scrollIntoView?.({ block: "nearest" });
}

/** The marks, drawn on the rows already on screen (no redraw). A row's flags (`data-flags`, what the driver reads) follow its class. */
function paintMarks(list, marks) {
  for (const li of list.querySelectorAll(".ft-row")) {
    const on = marks.includes(li.dataset["key"] ?? "");
    li.classList.toggle("marked", on);
    li.dataset["flags"] = flagsMarked(li.dataset["flags"], on);
  }
}

/** Mount the tree's view over `vm` into `mount`; returns the unmount. */
export function mountTreePanel(vm, mount) {
  ensureFilesStyle(mount);
  const el = document.createElement("div");
  el.className = "side files-view";
  el.dataset["part"] = "tree-view";
  el.innerHTML =
    `<div class="ft-head"><span class="ft-kernel host"></span><span class="ft-new" hidden></span>` +
    `<input class="ft-filter" data-part="tree-filter" placeholder="filter loaded" spellcheck="false" aria-label="filter the loaded tree"></div>` +
    `<ul class="ft-tree" data-part="tree-list" tabindex="0" role="tree"></ul>`;
  mount.appendChild(el);
  const h = { list: el.querySelector(".ft-tree"), hostLabel: el.querySelector(".ft-kernel.host"), newBadge: el.querySelector(".ft-new") };
  const filter = el.querySelector(".ft-filter");
  const { list, newBadge } = h;

  const rowOf = (e) => {
    const li = e.target.closest(".ft-row");
    if (li === null) return null;
    return { li, key: li.dataset["key"] ?? "", path: li.dataset["path"] ?? null, agent: li.dataset["agent"] };
  };

  list.addEventListener("click", (e) => {
    const r = rowOf(e);
    if (r === null) return;
    const part = ["del", "go", "tw"].find((p) => e.target.closest(`.${p}`) !== null) ?? "row";
    if (part !== "del" && part !== "go") list.focus();
    vm.click(r, part, { shift: e.shiftKey, focusClick: isFocusClick(e, vm.files.need("tree").mac) });
    // a double-click is the second click (#923): a click redraws the rows (its select), so the
    // `dblclick` after it would go to a row no longer in the list and never reach it
    if (e.detail === 2) vm.dblClick(r);
  });
  // a drag takes the marked rows that can be dragged, or the row it starts on (#134, #135)
  list.addEventListener("dragstart", (e) => {
    const r = rowOf(e);
    if (r === null || !r.li.draggable) return e.preventDefault();
    vm.dragStart(r.key);
    const items = vm.dragItems();
    if (items.length === 0 || e.dataTransfer === null) return e.preventDefault();
    e.dataTransfer.setData(DRAG_MIME, encodeDrag(items));
    e.dataTransfer.setData("text/plain", items.map((it) => (it.kind === "agent" ? it.id : it.path)).join("\n"));
    e.dataTransfer.effectAllowed = "copy";
  });
  list.addEventListener("keydown", (e) => {
    e.stopPropagation(); // the canvas's key guard: arrows are the tree's here
    if (vm.key(e.key, e.shiftKey)) e.preventDefault();
  });
  // ↓ from the filter goes into the tree; Esc clears it
  filter.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Escape") {
      filter.value = "";
      vm.setFilter("");
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      list.focus();
    }
  });
  filter.addEventListener("input", () => vm.setFilter(filter.value));
  newBadge.addEventListener("click", () => {
    const first = vm.firstFresh();
    if (first !== null) list.querySelector(`.ft-row[data-agent="${first}"]`)?.scrollIntoView?.({ block: "nearest" });
  });

  const offDraw = view(h, vm, draw);
  const offMarks = effect(() => paintMarks(list, vm.marks.value));
  return () => {
    offDraw();
    offMarks();
    el.remove();
  };
}
