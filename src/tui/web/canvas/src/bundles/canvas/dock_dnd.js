// THE DOCK'S DRAG TARGETS (#1099): the cells and the leaves a drag can land on, and the grey
// preview of the zone under the pointer. A DOM binder: the choice of the target and of its zone is
// `dock_state.js` `pickTarget` and `dock.js` `dropZone`; this reads the boxes and draws the preview.

import { zoneRect } from "./dock.js";
import { pickTarget } from "./dock_state.js";
import { OVERLAY_CSS } from "./dock_styles.js";

/** The parts this draws (a keyed part is its name and a colon). */
export const PARTS = ["dock-overlay"];

const rectOf = (el) => {
  const r = el.getBoundingClientRect();
  return { x: r.left, y: r.top, width: r.width, height: r.height };
};

/** Drawn and reachable: not hidden (a tab that is not shown), not detached. */
const live = (el) => {
  if (!el.isConnected) return false;
  const s = getComputedStyle(el);
  return s.visibility !== "hidden" && s.display !== "none";
};

/** The targets of a page: `register(id, el)` makes `el` agent `id`'s box (the way out is its `off`);
 *  `over(x, y, skip)` shows the zone under the pointer, `hit` only reads it, `end` takes the preview away. */
export function createDnd() {
  const targets = new Set();
  let overlay = null;
  globalThis.__dnd = targets; // DEBUG-REMOVE
  const hit = (x, y, skip) => pickTarget([...targets].filter((t) => live(t.el)).map((t) => ({ id: t.id, rect: rectOf(t.el) })), { x, y }, skip);
  globalThis.__hit = hit; // DEBUG-REMOVE
  const end = () => {
    overlay?.remove();
    overlay = null;
  };
  return {
    register(id, el) {
      const t = { id, el };
      targets.add(t);
      return () => targets.delete(t);
    },
    hit,
    end,
    over(x, y, skip) {
      const h = hit(x, y, skip);
      if (h === null) return end();
      if (overlay === null) {
        overlay = document.createElement("div");
        overlay.dataset.part = "dock-overlay";
        overlay.style.cssText = OVERLAY_CSS;
        document.body.appendChild(overlay);
      }
      const r = zoneRect(h.rect, h.zone);
      overlay.dataset.agent = h.id;
      overlay.dataset.zone = h.zone;
      Object.assign(overlay.style, { left: `${r.x}px`, top: `${r.y}px`, width: `${r.width}px`, height: `${r.height}px` });
      return h;
    },
  };
}
