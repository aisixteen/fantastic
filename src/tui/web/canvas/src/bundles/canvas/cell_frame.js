// A CELL'S FRAME ON THE CANVAS (#1366): its markup, and its head and far card drawn from what the page knows of the
// agent (`headOf`, canvas_state.js). The page (canvas.js) binds the controls.

import { icon, put } from "../../client/face.js";
import { drawFace } from "../../client/face_view.js";
import { headOf } from "./canvas_state.js";

/** The parts this draws (a keyed part is its name and a colon). */
export const PARTS = ["frame-head", "frame-face", "frame-title", "frame-line", "controls", "frame-body", "far-card", "lock", "reload", "min", "max", "close", "resize:"];

/** A frame's inner markup: its head (who the agent is and how it does, filled by `drawFrameHead`; lock, reload, min, max,
 * close), its body (the renderer's shadow host), the card it is from far away, and a handle on each corner. */
export const frameHtml = () => `
      <div class="frame-reach"></div>
      <div class="frame-head" data-part="frame-head">
        <span data-part="frame-face"></span>
        <span class="who"><b data-part="frame-title"></b><small data-part="frame-line"></small></span>
        <span class="locked-mark" title="locked">${icon("lock")}</span>
        <span class="actions" data-part="controls">
          <button type="button" class="lock" data-part="lock">${icon("unlock")}</button>
          <button type="button" class="reload" data-part="reload" title="reload the view" aria-label="reload the view">${icon("reload")}</button>
          <button type="button" class="min" data-part="min" title="minimize to its head (again: back)" aria-label="minimize to its head">${icon("min")}</button>
          <button type="button" class="max" data-part="max" title="view full (again: back)" aria-label="view full">${icon("max")}</button>
          <button type="button" class="close" data-part="close" title="hide: the agent keeps running (Shift+click: delete it)" aria-label="hide">${icon("close")}</button>
        </span>
      </div>
      <div class="frame-body" data-part="frame-body"></div>
      <div class="far-card" data-part="far-card" aria-hidden="true"></div>
      <div class="resize-handle se" data-part="resize:se" data-corner="se"></div>
      <div class="resize-handle sw" data-part="resize:sw" data-corner="sw"></div>
      <div class="resize-handle ne" data-part="resize:ne" data-corner="ne"></div>
      <div class="resize-handle nw" data-part="resize:nw" data-corner="nw"></div>
    `;

/** Draw the head and the far card of frame `el` for cell `c`; `said` is what the agent's view says of it. */
export function drawFrameHead(el, c, said) {
  const h = headOf(c, said);
  const part = (name) => el.querySelector(`:scope > [data-part="${name}"], :scope > .frame-head [data-part="${name}"]`);
  const far = part("far-card");
  put(far, "far", `<span></span><b></b><small></small>`);
  const [farFace, farName, farLine] = far.children;
  for (const box of [part("frame-face"), farFace]) drawFace(box, { ...h, robot: said?.robot, mood: said?.mood, handler: c.handler_module, of: c.id, near: el });
  put(part("lock"), `${h.locked}`, icon(h.locked ? "lock" : "unlock"));
  const title = part("frame-title");
  const line = part("frame-line");
  title.textContent = farName.textContent = h.name;
  title.title = h.tip;
  line.textContent = farLine.textContent = h.sub;
  line.className = farLine.className = h.state;
  el.classList.toggle("locked", h.locked);
  el.classList.toggle("chat", h.chat);
  const lock = part("lock");
  lock.classList.toggle("locked", h.locked);
  lock.title = h.lockTitle;
  lock.setAttribute("aria-label", h.lockTitle);
}
