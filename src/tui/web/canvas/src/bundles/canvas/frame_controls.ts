// THE FRAME'S CONTROLS, as the canvas's own `web_call`s (canvas_spec §5, waves §1.3).
// The page holds no CRUD: every control is one call to the opened canvas, which
// does the `update_agent` / `delete_agent` / `export_subtree` and its `user/memory`
// writes under its own lines. A move or a resize is sent ONCE, when the drag ends
// (never per frame); the canvas's `frame` event then places the frame.

export type Send = (payload: Record<string, unknown>) => void;

export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The smallest a resize makes a frame. */
export const MIN_W = 180;
export const MIN_H = 120;

/** The canvas calls each control sends. */
export function frameControls(send: Send) {
  return {
    /** a drag or a resize ended: the frame's box, whole pixels */
    moved: (id: string, b: Box): void => send({ type: "move", id, x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.w), h: Math.round(b.h) }),
    /** 🔒 / 🔓: the agent's delete lock on or off */
    lock: (id: string, on: boolean): void => send({ type: "lock", id, on }),
    /** ✕ hides (the agent runs on); Shift+✕ deletes the agent */
    close: (id: string, shiftKey: boolean): void => send(shiftKey ? { type: "delete", id } : { type: "hide", id }),
    hide: (id: string): void => send({ type: "hide", id }),
    show: (id: string): void => send({ type: "show", id }),
    /** ▁ and a double click on the head: minimized to its bar, again: back */
    min: (id: string): void => send({ type: "min", id }),
    /** ⤢: viewed full, again: back */
    max: (id: string): void => send({ type: "max", id }),
    /** 📌 (mobile): held on the screen's bottom, again: let go */
    pin: (id: string, on: boolean): void => send({ type: on ? "pin" : "unpin", id }),
    /** the cells' order (the mobile column's reorder) */
    order: (ids: readonly string[]): void => send({ type: "order", ids: [...ids] }),
    delete: (id: string): void => send({ type: "delete", id }),
    export: (id: string, path: string): void => send({ type: "export", id, path }),
  };
}

export type FrameControls = ReturnType<typeof frameControls>;

/** The box a drag puts the frame at: a MOVE shifts it; a RESIZE moves the corner
 *  dragged (`se`, `sw`, `ne`, `nw`) and keeps the opposite one. `dx`/`dy` are
 *  screen pixels, `z` the zoom. */
export function dragged(origin: Box, z: number, dx: number, dy: number, corner: string | null): Box {
  const wx = dx / z;
  const wy = dy / z;
  if (corner === null) return { x: origin.x + wx, y: origin.y + wy, w: origin.w, h: origin.h };
  const west = corner.includes("w");
  const north = corner.includes("n");
  const w = Math.max(MIN_W, west ? origin.w - wx : origin.w + wx);
  const h = Math.max(MIN_H, north ? origin.h - wy : origin.h + wy);
  return { x: west ? origin.x + origin.w - w : origin.x, y: north ? origin.y + origin.h - h : origin.y, w, h };
}

/** Something mouse events reach (the window; a test's EventTarget). */
export interface Events {
  addEventListener(type: string, fn: (e: Event) => void): void;
  removeEventListener(type: string, fn: (e: Event) => void): void;
}

/** One drag, from the press at (`sx`, `sy`): every move draws (`draw`), the release
 *  ends it (`done`, once, with the last box). */
export function trackDrag(win: Events, sx: number, sy: number, origin: Box, z: number, corner: string | null, draw: (b: Box) => void, done: (b: Box) => void): void {
  let last = origin;
  const move = (e: Event): void => {
    const m = e as MouseEvent;
    last = dragged(origin, z, m.clientX - sx, m.clientY - sy, corner);
    draw(last);
  };
  const up = (): void => {
    win.removeEventListener("mousemove", move);
    win.removeEventListener("mouseup", up);
    done(last);
  };
  win.addEventListener("mousemove", move);
  win.addEventListener("mouseup", up);
}
