// THE DOCK'S VIEW (#1099): a layout tree drawn in a box, as the DOM — split parts with handles,
// tabs with a strip, each leaf one agent's own view mounted by the backend. A DOM binder: what the
// tree is and how it changes is `dock.js`; this reads the pointer and binds the tree to elements.
//
// The backend it draws for (a view group's page view, or the column view):
//   layout()            the tree now
//   edit(tree)          the page's own edit (a tab picked, a split resized)
//   leaf(id, el)        mount agent `id`'s view in `el`; returns its way out
//   title(id)           the name a tab shows
//   head(id, draw)      draw({name, sub, state, handler}) now and on each change: what a leaf's head shows; the way out
//   drop({id, target, zone})   a leaf or tab dragged onto agent `target`'s zone
//   out({id, x, y})     a leaf or tab dragged out of the box onto the screen point
//
// A leaf stays mounted while its tab is not the one shown (hidden, not unmounted), so a terminal
// keeps streaming: only a change of the tree's SHAPE builds the boxes again, and the leaves'
// own elements are moved, not made again, each scroller in them put back where it stood.

import { members, resize, show } from "./dock.js";
import { DOCK_CSS } from "./dock_styles.js";
import { drawFace } from "../../client/face_view.js";
import { inPlace } from "./scroll_places.js";

/** The parts this draws (a keyed part is its name and a colon). */
export const PARTS = ["dock", "leaf", "leaf-head", "leaf-title", "leaf-line", "leaf-body", "tab:", "dock-handle"];

const make = (tag, cls, part) => {
  const e = document.createElement(tag);
  e.className = cls;
  if (part !== undefined) e.dataset.part = part;
  return e;
};

const at = (tree, path) => path.reduce((n, i) => n.items[i], tree);

/** The tree's shape: its nesting and its leaves, not which tab is shown or how wide a part is. */
function shapeOf(n) {
  if (n === null) return "-";
  if (n.kind === "leaf") return `l:${n.id}`;
  return `${n.kind === "tabs" ? "t" : n.dir}(${n.items.map(shapeOf).join(",")})`;
}

/** Draw the dock of `o.backend` in `o.host` (its style into `o.root`); `o.dnd` holds the targets
 *  a drag lands on. Returns the way out. */
export function mountDock(o) {
  const { host, root, backend, dnd } = o;
  const style = document.createElement("style");
  style.textContent = DOCK_CSS;
  root.appendChild(style);
  const top = make("div", `dock${o.cols ? " cols" : ""}`, "dock");
  if (o.id !== undefined) top.dataset.agent = o.id;
  host.appendChild(top);
  // under the last column of a phone: where a cell is added
  o.tail?.(host);
  const panes = new Map();
  let tree = null;
  let shape = "";
  let patchers = [];

  const paneOf = (id) => {
    let p = panes.get(id);
    if (p !== undefined) return p;
    const el = make("div", "dock-leaf", "leaf");
    el.dataset.agent = id;
    const head = make("div", "dock-leaf-head", "leaf-head");
    const face = make("span", "dock-face");
    const name = make("b", "", "leaf-title");
    const line = make("small", "", "leaf-line");
    head.append(face, name, line);
    head.addEventListener("pointerdown", (e) => drag(e, id));
    const body = make("div", "dock-leaf-body", "leaf-body");
    el.append(head, body);
    // the leaf's head says who the agent is, so its view draws no head of its own; in tabs there is no such head
    const offHead = backend.head(id, (h) => {
      name.textContent = h.name;
      line.textContent = h.sub;
      line.className = h.state;
      drawFace(face, { ...h, of: id, near: el });
    });
    const off = backend.leaf(id, body);
    p = { el, head, body, off: (...gone) => (offHead(), off?.(...gone)), unreg: dnd.register(id, el) };
    panes.set(id, p);
    return p;
  };

  // ─── a drag of a leaf or a tab: the grey zone under the pointer, then a drop or the way out ───
  const drag = (e, id) => {
    if (e.button !== 0) return;
    const [sx, sy] = [e.clientX, e.clientY];
    let on = false;
    const move = (ev) => {
      on = on || Math.hypot(ev.clientX - sx, ev.clientY - sy) > 5;
      if (on) dnd.over(ev.clientX, ev.clientY, id);
    };
    const done = (ev) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", done);
      window.removeEventListener("pointercancel", done);
      if (!on) return;
      const h = dnd.hit(ev.clientX, ev.clientY, id);
      dnd.end();
      const r = top.getBoundingClientRect();
      const within = ev.clientX >= r.left && ev.clientX <= r.right && ev.clientY >= r.top && ev.clientY <= r.bottom;
      if (h !== null) backend.drop({ id, target: h.id, zone: h.zone });
      else if (!within) backend.out({ id, x: ev.clientX, y: ev.clientY });
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", done);
    window.addEventListener("pointercancel", done);
  };

  // ─── a split's handle: the two parts beside it take the pointer's move ───
  const handle = (box, path, i, parts) => {
    const h = make("div", "dock-handle", "dock-handle");
    h.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      h.setPointerCapture(e.pointerId);
      h.classList.add("on");
      const base = tree;
      const row = at(base, path).dir === "row";
      const size = row ? box.getBoundingClientRect().width : box.getBoundingClientRect().height;
      const start = row ? e.clientX : e.clientY;
      const move = (ev) => {
        const delta = ((row ? ev.clientX : ev.clientY) - start) / Math.max(1, size);
        tree = resize(base, path, i, delta);
        // the parts are set live, the model is written once, on release
        const s = at(tree, path).sizes;
        parts.forEach((p, k) => (p.style.flexGrow = String(s[k])));
      };
      const up = () => {
        h.classList.remove("on");
        h.removeEventListener("pointermove", move);
        h.removeEventListener("pointerup", up);
        h.removeEventListener("pointercancel", up);
        backend.edit(tree);
      };
      h.addEventListener("pointermove", move);
      h.addEventListener("pointerup", up);
      h.addEventListener("pointercancel", up);
    });
    return h;
  };

  // ─── the boxes of a tree ───
  const build = (n, path, inTabs) => {
    if (n.kind === "leaf") {
      const p = paneOf(n.id);
      p.el.classList.toggle("in-tabs", inTabs);
      p.body.toggleAttribute("data-host-head", !inTabs);
      return p.el;
    }
    if (n.kind === "split") return buildSplit(n, path);
    return buildTabs(n, path);
  };
  const buildSplit = (n, path) => {
    const box = make("div", `dock-split ${n.dir}`);
    box.style.setProperty("--parts", String(n.items.length));
    const parts = n.items.map((c, i) => {
      const p = make("div", "dock-part");
      p.appendChild(build(c, [...path, i], false));
      return p;
    });
    parts.forEach((p, i) => {
      if (i > 0) box.appendChild(handle(box, path, i - 1, parts));
      box.appendChild(p);
    });
    patchers.push((t) => parts.forEach((p, i) => (p.style.flexGrow = String(at(t, path).sizes[i]))));
    return box;
  };
  const buildTabs = (n, path) => {
    const box = make("div", "dock-tabs");
    const strip = make("div", "dock-strip");
    const stack = make("div", "dock-stack");
    const tabs = [];
    const pages = [];
    n.items.forEach((c, i) => {
      const first = members(c)[0];
      const tab = make("button", "dock-tab", `tab:${first}`);
      tab.type = "button";
      tab.dataset.agent = first;
      tab.textContent = backend.title(first);
      tab.addEventListener("pointerdown", (e) => drag(e, first));
      tab.addEventListener("click", () => {
        tree = show(tree, path, i);
        patch();
        backend.edit(tree);
      });
      strip.appendChild(tab);
      tabs.push(tab);
      const page = make("div", "dock-page");
      page.appendChild(build(c, [...path, i], c.kind === "leaf"));
      stack.appendChild(page);
      pages.push(page);
    });
    box.append(strip, stack);
    patchers.push((t) => {
      const active = at(t, path).active;
      tabs.forEach((b, i) => b.setAttribute("aria-selected", String(i === active)));
      pages.forEach((p, i) => p.classList.toggle("on", i === active));
    });
    return box;
  };

  const patch = () => patchers.forEach((f) => f(tree));
  const render = (next) => {
    tree = next;
    const want = new Set(members(tree));
    for (const [id, p] of panes) {
      if (want.has(id)) continue;
      p.off?.();
      p.unreg();
      p.el.remove();
      panes.delete(id);
    }
    const s = shapeOf(tree);
    if (s !== shape) {
      shape = s;
      patchers = [];
      if (tree === null) {
        const empty = make("div", "dock-empty");
        empty.textContent = o.empty;
        top.replaceChildren(empty);
      } else {
        inPlace([...panes.values()].map((p) => p.el), () => {
          top.replaceChildren(build(tree, [], false));
          // the tabs shown are on: what is not drawn takes no scroll place
          patch();
        });
      }
    }
    patch();
  };

  render(backend.layout());
  const off = backend.onLayout((next) => render(next));
  return () => {
    off();
    for (const p of panes.values()) {
      p.off?.();
      p.unreg();
    }
    panes.clear();
    top.remove();
    style.remove();
  };
}
