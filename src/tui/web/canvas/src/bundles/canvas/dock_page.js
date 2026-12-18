// THE DOCK ON THE PAGE (#1099): the canvas's view groups, joined to the page. It keeps the
// groups' layouts (read once, then each `layout` event of the group), tells the canvas which cells
// are docked (their own frames are not drawn), serves the group's view (`ctx.page.dock`), takes the
// drops of a cell's head and of a tree row, and draws the column view as one more dock. What is
// decided is `dock_state.js` and `dock.js`; this binds it to the socket and the DOM.

import { insert, members, normalize } from "./dock.js";
import { createDnd } from "./dock_dnd.js";
import { bookWith, columnsKey, columnsOf, columnsRead, dockedOf, dropSteps, isGroup, marksOf, onlyAgent, outSteps, releaseSteps, swept } from "./dock_state.js";
import { mountDock } from "./dock_view.js";

/** The strip at the canvas's top the view switch sits in. */
const STRIP = 28;

/** The page's dock: `o` is {ws, canvas, store, el, cells(), ask(payload), toast(text), embed(id, el), land(items, x, y), redraw(), tell(marks), group()}
 *  (`group()`: the canvas's `group` preset, the record a new view group is made from). */
export function createDocking(o) {
  const dnd = createDnd();
  let book = new Map();
  let docked = new Map();
  const watching = new Map();
  const issued = new Set();
  const title = (id) => o.cells().get(id)?.display_name || id;

  // ─── the groups' layouts ───
  const setTree = (group, tree, quiet) => {
    book = bookWith(book, group, tree);
    docked = dockedOf(book, o.cells());
    if (!quiet) o.redraw();
    o.tell(marksOf(docked));
  };
  const watch = (group) => {
    const off = o.ws.watch(group, (p) => p["type"] === "layout" && setTree(group, normalize(p["layout"]), false));
    watching.set(group, off);
    void o.ws.reflect(group).then((r) => setTree(group, normalize(r?.layout), false));
  };
  /** The cells now: the groups among them are followed, those gone dropped; the members whose cell is gone are swept out. Returns member -> group. */
  const track = (cells) => {
    for (const c of cells.values()) if (isGroup(c) && !watching.has(c.id)) watch(c.id);
    for (const [id, off] of [...watching]) {
      if (cells.has(id)) continue;
      off();
      watching.delete(id);
      book = bookWith(book, id, null);
    }
    docked = dockedOf(book, cells);
    for (const [group, kept] of swept(book, cells)) {
      const key = `${group}:${JSON.stringify(kept)}`;
      // the layout without the gone member is written; a group left with fewer than two
      // members is deleted by its canvas on that update (the page deletes nothing itself)
      if (!issued.has(key)) {
        issued.add(key);
        void o.ws.call(group, { type: "layout", layout: kept ?? {} });
      }
    }
    return docked;
  };

  // ─── a drop: its steps, run in order ───
  const run = async (steps) => {
    for (const s of steps) {
      if (s.kind === "say") o.toast(s.text);
      else if (s.kind === "land") o.land([{ kind: "agent", id: s.id }], s.x, s.y);
      else if (s.kind === "create") {
        const r = await o.ask(s.payload);
        if (typeof r?.id === "string") setTree(r.id, s.layout, false);
      } else {
        const r = await o.ws.call(s.group, s.kind === "undock" ? { type: "undock", id: s.id } : { type: "dock", id: s.id, target: s.target, zone: s.zone });
        if (typeof r?.error === "string") o.toast(`✕ ${r.error}`);
      }
    }
  };
  const dropNow = async (id, target, zone) => {
    if (cols !== null && members(cols.tree).includes(id) && members(cols.tree).includes(target)) return cols.edit(insert(cols.tree, target, zone, id));
    // the group preset is read only for a drop that makes a new group: a dock into a group
    // that is there needs none
    const makes = dropSteps(docked, o.cells(), id, target, zone, {}).some((s) => s.kind === "create");
    return run(dropSteps(docked, o.cells(), id, target, zone, makes ? await o.group() : null));
  };
  /** A drop, its failure said (a socket down mid-drop), never an unhandled rejection. */
  const drop = (id, target, zone) => dropNow(id, target, zone).catch((e) => o.toast(`✕ ${e instanceof Error ? e.message : String(e)}`));

  // ─── what the canvas feeds it: a frame's box, a cell head's drag, a tree row's drag ───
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
      if (took) void drop(id, h.id, h.zone);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up, true);
    return (box) => took || moved(box);
  };
  /** Tree rows dropped at a screen point: on a cell or a leaf they dock there; on empty canvas they land as before, the members among them leaving their groups first. */
  const dropped = async (items, x, y) => {
    const id = onlyAgent(items);
    const h = id === null ? null : dnd.hit(x, y, id);
    dnd.end();
    if (h !== null) return drop(id, h.id, h.zone);
    await run(releaseSteps(docked, items));
    return o.land(items, x, y);
  };

  // ─── a group's own view (`ctx.page.dock`) ───
  const service = (ctx) => {
    let tree = normalize(ctx.reflect?.layout);
    const ears = new Set();
    const off = ctx.agent.on((p) => {
      if (p["type"] !== "layout") return;
      tree = normalize(p["layout"]);
      for (const f of ears) f(tree);
    });
    const backend = {
      layout: () => tree,
      onLayout: (f) => (ears.add(f), () => ears.delete(f)),
      edit: (t) => void ctx.agent.call({ type: "layout", layout: t }),
      leaf: (id, el) => ctx.page.mount(id, el),
      title,
      drop: (d) => void drop(d.id, d.target, d.zone),
      out: (d) => void run(outSteps(docked, d.id, d)),
    };
    const unmount = mountDock({ host: ctx.body, root: ctx.root, backend, dnd, id: ctx.id });
    return () => {
      off();
      unmount();
    };
  };

  // ─── THE COLUMN VIEW as a dock: one root `split row` of every shown cell, the browser's own tree ───
  let cols = null;
  let saved = (() => {
    try {
      return columnsRead(o.store?.getItem(columnsKey(o.canvas)) ?? "");
    } catch {
      return null;
    }
  })();
  const colHost = document.createElement("div");
  colHost.dataset.part = "col-dock";
  colHost.hidden = true;
  colHost.style.cssText = `position: absolute; left: 0; right: 0; top: ${STRIP}px; bottom: 0; z-index: 2; overflow: hidden;`;
  o.el.appendChild(colHost);
  const startColumns = (tree) => {
    const ears = new Set();
    const c = {
      tree,
      ears,
      edit(next) {
        c.tree = next;
        saved = next;
        try {
          o.store?.setItem(columnsKey(o.canvas), JSON.stringify(next));
        } catch {
          /* the choice lasts as long as the page */
        }
        for (const f of ears) f(next);
      },
      off: null,
    };
    const shadow = colHost.shadowRoot ?? colHost.attachShadow({ mode: "open" });
    const box = document.createElement("div");
    box.style.cssText = "width: 100%; height: 100%;";
    shadow.appendChild(box);
    const backend = {
      layout: () => c.tree,
      onLayout: (f) => (ears.add(f), () => ears.delete(f)),
      edit: (t) => c.edit(t),
      leaf: (id, el) => o.embed(id, el),
      title,
      drop: (d) => void drop(d.id, d.target, d.zone),
      out: () => {},
    };
    const unmount = mountDock({ host: box, root: shadow, backend, dnd, cols: true });
    c.off = () => {
      unmount();
      box.remove();
    };
    return c;
  };
  /** THE ONE SWITCH POINT of the column view: `ids` are the cells drawn as columns (null: the view is not col, nothing is drawn here). */
  const columns = (ids) => {
    if (ids === null) {
      cols?.off();
      cols = null;
      colHost.hidden = true;
      return;
    }
    colHost.hidden = false;
    const tree = columnsOf(cols?.tree ?? saved, ids);
    if (cols === null) cols = startColumns(tree);
    else if (JSON.stringify(tree) !== JSON.stringify(cols.tree)) {
      cols.tree = tree;
      for (const f of cols.ears) f(tree);
    }
  };

  return {
    dnd,
    track,
    columns,
    register,
    dragCell,
    dropped,
    service,
    docked: () => docked,
    over: (x, y) => void dnd.over(x, y, null),
    end: () => dnd.end(),
    tell: () => o.tell(marksOf(docked)),
  };
}
