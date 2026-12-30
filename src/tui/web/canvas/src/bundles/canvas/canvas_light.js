// THE FREE CANVAS'S LOOK AND ITS CAMERA'S WAY (#1366): the dots that move with the camera, the glow behind the
// chosen cell, the text of an empty canvas, the cards of a far one, and the few frames a camera takes to come where it
// goes. A DOM binder: what is chosen, far or empty is `canvas_vm.js`. All of it moves by transform; none of it is
// drawn while the page rests.

import { effect, untracked } from "../../client/vm.js";
import { gridOf } from "./canvas_state.js";
import { onMac } from "./viewer.js";

/** The parts this draws. */
export const PARTS = ["canvas-empty"];

const layer = (cls) => {
  const el = document.createElement("div");
  el.className = cls;
  el.setAttribute("aria-hidden", "true");
  return el;
};

const at = (x, y) => `translate(${Math.round(x)}px, ${Math.round(y)}px)`;

/** The light's two layers, put into `canvas`: `dots(camera)` keeps the dots with the camera; `at(box, camera, state)`
 *  takes the glow behind the box of the chosen cell, in the colour of how it does (no box: no glow). */
export function mountLight(canvas) {
  const glow = layer("canvas-glow");
  const grid = layer("canvas-grid");
  canvas.append(glow, grid);
  return {
    dots(c) {
      const g = gridOf(c);
      grid.style.transform = `${at(g.x - g.step, g.y - g.step)} scale(${g.step / 40})`;
    },
    at(b, c, state = "") {
      glow.classList.toggle("on", b !== undefined);
      if (b === undefined) return;
      glow.style.transform = at((b.x + b.w / 2) * c.z + c.ox, (b.y + b.h / 2) * c.z + c.oy);
      glow.dataset.state = state;
    },
  };
}

const GLIDE_MS = 320;
const slowing = (t) => 1 - (1 - t) ** 3;

/** Whether the camera may take its time: only where it is seen, and never for a person who asked for less motion. */
export const canGlide = () => !document.hidden && globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches === false;

/** Do `go` once the person has pressed anything on the page: a pick the agents list makes by itself as the page opens
 *  scrolls nothing. */
export const oncePressed = (go) => {
  if (navigator.userActivation?.hasBeenActive ?? true) go();
};

/** Take the view-model's camera along its way (`vm.glide`) until it is there or it goes another way; `moving` is told each frame. */
export function glideAlong(vm, moving) {
  const way = vm.glide.peek();
  if (way === null) return;
  const t0 = performance.now();
  const step = (now) => {
    if (vm.glide.peek() !== way) return;
    moving();
    vm.glideTick(slowing(Math.min(1, Math.max(0, now - t0) / GLIDE_MS)));
    requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}

/** The view in `host` is drawn in the shared GL scene, behind the page: no plate over it, in its frame or in a dock within one. */
export function seeThrough(host) {
  for (let el = host; el; el = el.getRootNode().host) el.closest(".agent-frame, .dock-leaf")?.classList.add("see-through");
}

/** The agent whose cell or column the event `e` is on, or null: the bare canvas. */
export function cellAt(e) {
  const el = e.target.closest(".agent-frame") ?? e.composedPath().find((n) => n.dataset?.part === "leaf");
  return el?.dataset.agent ?? null;
}

/** THE CHOSEN CELL: the one pressed or focused last; a press beside the cells chooses none. */
export function onChoose(canvas, vm) {
  canvas.addEventListener("pointerdown", (e) => vm.choose(cellAt(e)), true);
  canvas.addEventListener("focusin", (e) => {
    const id = cellAt(e);
    if (id !== null) vm.choose(id);
  });
}

/** The browser scrolls the canvas itself to a field that takes the keyboard outside the window (Tab, a script's focus):
 *  the camera goes there in its place, and the canvas stands where it stood. */
export function scrollIsCamera(canvas, vm) {
  canvas.addEventListener("scroll", () => {
    const { scrollLeft: x, scrollTop: y } = canvas;
    if (x === 0 && y === 0) return;
    canvas.scrollTo(0, 0);
    vm.scrolled(x, y);
  });
}

/** What an empty canvas says: how to begin. */
export function emptyText(vm) {
  const el = document.createElement("div");
  el.className = "canvas-empty";
  el.dataset["part"] = "canvas-empty";
  effect(() => {
    el.hidden = !vm.empty.value;
    el.innerHTML = `<b>This canvas is empty</b><span>${vm.narrow.value ? "Double-tap to add something" : `Double-click where you want something, or press <kbd>${onMac() ? "⌘K" : "Ctrl K"}</kbd>`}</span>`;
  });
  return el;
}

/** Far away every cell is a card; its text keeps its size on the screen (a quarter's step: not a new style on every frame). */
export function drawFar(canvas, world, vm) {
  effect(() => {
    const far = vm.far.value;
    canvas.classList.toggle("far", far);
    if (far) world.style.setProperty("--iz", String(Math.round(4 / vm.camera.value.z) / 4));
  });
}

/** The chosen cell marked among `frames`, the light behind it: once when another one is chosen, when the camera takes a
 *  way, or when how its agent does changed (`heads`). Returns the drawing, for frames made or moved since. */
export function chosenDrawn({ frames, vm, light, boxOf, heads }) {
  const draw = () => {
    const at = vm.at.value;
    const said = heads.value;
    vm.glide.value;
    for (const [id, f] of frames) f.el.classList.toggle("chosen", id === at);
    const f = frames.get(at);
    light.at(f && boxOf(f.el), vm.camera.peek(), said.get(f?.cell.id)?.state);
  };
  effect(draw);
  return () => untracked(draw);
}
