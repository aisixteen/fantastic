// THE DOCK ON THE PAGE (#1099): the canvas's view groups, joined to the page. What it keeps and
// decides is `dock_vm.js` (a view-model over `dock.js` and `dock_state.js`); this binds it to the
// DOM: the frames' boxes the drags land on, a cell head's drag, a group's own view
// (`ctx.page.dock`) and the column view drawn as one more dock.

import { effect, untracked } from "../../client/vm.js";
import { DockVM, GroupVM } from "./dock_vm.js";
import { createDnd } from "./dock_dnd.js";
import { columnLeaf, dragOver, isGroup, ofCells } from "./dock_state.js";
import { mountDock } from "./dock_view.js";
import { leafHead } from "./canvas_state.js";
import { SWITCH_H } from "./view_mode.js";

/** `f(value)` on each change of `sig` after now; returns the way out. */
const changes = (sig, f) => {
  let first = true;
  return effect(() => {
    const v = sig.value;
    if (first) first = false;
    else untracked(() => f(v));
  });
};

/** The page's dock: `o` is {ws, canvas, store, el, cells(), ask(payload), toast(text), embed(id, el), land(items, x, y), redraw(), tell(marks), group(), said(id), lists, tail?(host)}
 *  (`said(id)`: what agent `id`'s view says of it, a signal's read; `lists`: the page has the view switch over the columns; `tail(host)`: draws what stands after the columns; `group()`: the canvas's `group` preset, the record a new view group is made from). */
export function createDocking(o) {
  const dnd = createDnd();
  const vm = new DockVM({ ...o, dnd });

  // ─── what the canvas feeds it: a frame's box, a cell head's drag ───
  const register = (cell, el) => (isGroup(cell) ? () => {} : dnd.register(cell.id, el));
  /** A cell's head is being dragged: the zone under the pointer shows. `moved` is what ends the drag where nothing took it: it is
   *  called with the box, and not called when a dock took the drop. A press that stays where it is (`from`, its event) is
   *  no drag: over a cell that lies under this one it docks nothing. */
  const dragCell = (from, id, moved) => {
    let took = false;
    const drag = dragOver(from, dnd, id);
    const move = (e) => drag.over(e);
    const up = (e) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up, true);
      const h = drag.hit(e);
      dnd.end();
      took = h !== null;
      if (took) void vm.drop(id, h.id, h.zone);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up, true);
    return (box) => took || moved(box);
  };

  /** What a dock's view asks of its page: the tree (and its changes), the edit, a leaf's view, the names, the drops. */
  const backendOf = (tree, edit, leaf, out) => ({
    layout: () => tree.peek(),
    onLayout: (f) => changes(tree, (t) => t !== null && f(t)),
    edit,
    leaf,
    title: (id) => vm.title(id),
    // what stands at the head of a leaf, drawn again when its agent's name or state changed
    head: (id, draw) =>
      effect(() => {
        const h = leafHead([vm.cells.value, o.cells()], id, o.said(id));
        untracked(() => draw(h));
      }),
    drop: (d) => void vm.drop(d.id, d.target, d.zone),
    out,
  });

  // ─── a group's own view (`ctx.page.dock`) ───
  const service = (ctx) => {
    const group = new GroupVM({ agent: ctx.agent, reflect: ctx.reflect, onReconnect: ctx.page.onReconnect });
    const backend = backendOf(group.tree, (t) => group.edit(t), (id, el) => ctx.page.mount(id, el), (d) => void vm.out(d));
    const unmount = mountDock({ host: ctx.body, root: ctx.root, backend: ofCells(backend, o.cells), dnd, id: ctx.id, empty: "nothing docked" });
    return () => {
      unmount();
      group.dispose();
    };
  };

  // ─── THE COLUMN VIEW as a dock: one root `split col` of every shown cell, the browser's own tree ───
  const colHost = document.createElement("div");
  colHost.dataset.part = "col-dock";
  colHost.hidden = true;
  colHost.style.cssText = `position: absolute; left: 0; right: 0; top: ${SWITCH_H}px; bottom: 0; z-index: 2; overflow: hidden;`;
  o.el.appendChild(colHost);
  const startColumns = () => {
    const shadow = colHost.shadowRoot ?? colHost.attachShadow({ mode: "open" });
    const box = document.createElement("div");
    box.style.cssText = "width: 100%; height: 100%;";
    shadow.appendChild(box);
    // a column whose cell was deleted is taken down gone (`columnLeaf`), as a deleted cell's frame is
    const backend = backendOf(vm.colTree, (t) => vm.editColumns(t), columnLeaf(o.embed, o.cells), () => {});
    const unmount = mountDock({ host: box, root: shadow, backend, dnd, cols: true, empty: "", tail: o.tail });
    return () => {
      unmount();
      box.remove();
    };
  };
  let stopColumns = null;
  vm.effect(() => {
    const on = vm.colsOn.value;
    colHost.hidden = !on;
    untracked(() => {
      if (on) stopColumns ??= startColumns();
      else {
        stopColumns?.();
        stopColumns = null;
      }
    });
  });

  /** The column view goes to agent `id`'s column (a phone's: down to it). */
  const show = (id) => {
    const leaf = colHost.shadowRoot?.querySelector(`[data-part="leaf"][data-agent="${CSS.escape(id)}"]`);
    leaf?.closest(".dock-part")?.scrollIntoView({ block: "start", inline: "nearest" });
  };

  return {
    dnd,
    show,
    track: (cells) => vm.track(cells),
    reread: () => vm.reread(),
    columns: (ids) => vm.columns(ids),
    register,
    dragCell,
    dropped: (items, x, y) => vm.dropped(items, x, y),
    service,
    docked: () => vm.docked.value,
    over: (x, y) => vm.over(x, y),
    end: () => vm.end(),
    tell: () => vm.tell(),
  };
}
