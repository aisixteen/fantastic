// THE DOCK ON THE PAGE (#1099): the canvas's view groups, joined to the page. What it keeps and
// decides is `dock_vm.js` (a view-model over `dock.js` and `dock_state.js`); this binds it to the
// DOM: the frames' boxes the drags land on, a cell head's drag, a group's own view
// (`ctx.page.dock`) and the column view drawn as one more dock.

import { effect, untracked } from "../../client/vm.js";
import { DockVM, GroupVM } from "./dock_vm.js";
import { createDnd } from "./dock_dnd.js";
import { columnLeaf, isGroup, ofCells } from "./dock_state.js";
import { mountDock } from "./dock_view.js";

/** The strip at the canvas's top the view switch sits in. */
const STRIP = 28;

/** `f(value)` on each change of `sig` after now; returns the way out. */
const changes = (sig, f) => {
  let first = true;
  return effect(() => {
    const v = sig.value;
    if (first) first = false;
    else untracked(() => f(v));
  });
};

/** The page's dock: `o` is {ws, canvas, store, el, cells(), ask(payload), toast(text), embed(id, el), land(items, x, y), redraw(), tell(marks), group()}
 *  (`group()`: the canvas's `group` preset, the record a new view group is made from). */
export function createDocking(o) {
  const dnd = createDnd();
  const vm = new DockVM({ ...o, dnd });

  // ─── what the canvas feeds it: a frame's box, a cell head's drag ───
  const register = (cell, el) => (isGroup(cell) ? () => {} : dnd.register(cell.id, el));
  /** A cell's head is being dragged: the zone under the pointer shows. `moved` is what ends the drag where nothing took it: it is
   *  called with the box, and not called when a dock took the drop. */
  const dragCell = (id, moved) => {
    let took = false;
    const move = (e) => dnd.over(e.clientX, e.clientY, id);
    const up = (e) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up, true);
      const h = dnd.hit(e.clientX, e.clientY, id);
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
    drop: (d) => void vm.drop(d.id, d.target, d.zone),
    out,
  });

  // ─── a group's own view (`ctx.page.dock`) ───
  const service = (ctx) => {
    const group = new GroupVM({ agent: ctx.agent, reflect: ctx.reflect, onReconnect: ctx.page.onReconnect });
    const backend = backendOf(group.tree, (t) => group.edit(t), (id, el) => ctx.page.mount(id, el), (d) => void vm.out(d));
    const unmount = mountDock({ host: ctx.body, root: ctx.root, backend: ofCells(backend, o.cells), dnd, id: ctx.id });
    return () => {
      unmount();
      group.dispose();
    };
  };

  // ─── THE COLUMN VIEW as a dock: one root `split row` of every shown cell, the browser's own tree ───
  const colHost = document.createElement("div");
  colHost.dataset.part = "col-dock";
  colHost.hidden = true;
  colHost.style.cssText = `position: absolute; left: 0; right: 0; top: ${STRIP}px; bottom: 0; z-index: 2; overflow: hidden;`;
  o.el.appendChild(colHost);
  const startColumns = () => {
    const shadow = colHost.shadowRoot ?? colHost.attachShadow({ mode: "open" });
    const box = document.createElement("div");
    box.style.cssText = "width: 100%; height: 100%;";
    shadow.appendChild(box);
    // a column whose cell was deleted is taken down gone (`columnLeaf`), as a deleted cell's frame is
    const backend = backendOf(vm.colTree, (t) => vm.editColumns(t), columnLeaf(o.embed, o.cells), () => {});
    const unmount = mountDock({ host: box, root: shadow, backend, dnd, cols: true });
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

  return {
    dnd,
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
