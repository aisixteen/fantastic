// THE FRAME'S CONTROLS, as the canvas's own verbs.
// The page holds no CRUD: every control is one call to the opened canvas, which
// does the `update_agent` / `delete_agent` and its `user/memory`
// writes under its own lines. A move or a resize is sent ONCE, when the drag ends
// (never per frame); the canvas's `frame` event then places the frame.

/** The smallest a resize makes a frame. */
export const MIN_W = 180;
export const MIN_H = 120;

/** The canvas calls each control sends. */
export function frameControls(send) {
  return {
    /** a drag or a resize ended: the frame's box, whole pixels */
    moved: (id, b) => send({ type: "move", id, x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.w), h: Math.round(b.h) }),
    /** 🔒 / 🔓: the agent's delete lock on or off */
    lock: (id, on) => send({ type: "lock", id, on }),
    /** ✕ hides (the agent runs on); Shift+✕ deletes the agent */
    close: (id, shiftKey) => send(shiftKey ? { type: "delete", id } : { type: "hide", id }),
    hide: (id) => send({ type: "hide", id }),
    show: (id) => send({ type: "show", id }),
    /** ▁ and a double click on the head: minimized to its bar, again: back */
    min: (id) => send({ type: "min", id }),
    /** ⤢: viewed full, again: back */
    max: (id) => send({ type: "max", id }),
    delete: (id) => send({ type: "delete", id }),
  };
}

/** The box a drag puts the frame at: a MOVE shifts it; a RESIZE moves the corner
 *  dragged (`se`, `sw`, `ne`, `nw`) and keeps the opposite one. `dx`/`dy` are
 *  screen pixels, `z` the zoom. */
export function dragged(origin, z, dx, dy, corner) {
  const wx = dx / z;
  const wy = dy / z;
  if (corner === null) return { x: origin.x + wx, y: origin.y + wy, w: origin.w, h: origin.h };
  const west = corner.includes("w");
  const north = corner.includes("n");
  const w = Math.max(MIN_W, west ? origin.w - wx : origin.w + wx);
  const h = Math.max(MIN_H, north ? origin.h - wy : origin.h + wy);
  return { x: west ? origin.x + origin.w - w : origin.x, y: north ? origin.y + origin.h - h : origin.y, w, h };
}

/** One drag, from the press at (`sx`, `sy`): every move draws (`draw`), the release
 *  ends it (`done`, once, with the last box). */
export function trackDrag(win, sx, sy, origin, z, corner, draw, done) {
  let last = origin;
  const move = (e) => {
    const m = e;
    last = dragged(origin, z, m.clientX - sx, m.clientY - sy, corner);
    draw(last);
  };
  const up = () => {
    win.removeEventListener("mousemove", move);
    win.removeEventListener("mouseup", up);
    done(last);
  };
  win.addEventListener("mousemove", move);
  win.addEventListener("mouseup", up);
}
