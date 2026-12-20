import { worldAt } from "../files/drag.js";
import { effect } from "../../client/vm.js";

// The canvas WebGL host: ONE shared THREE renderer/scene/camera (locked to the
// canvas pan/zoom) hosting one THREE.Group per GL part. A part is a gl SOURCE
// (text, run as new Function(THREE, scene, t, onFrame, cleanup)) or a function
// taking the same five arguments; `scene` is the part's own group, so a part is
// disposed and remade in place without touching the others. A GL background is
// one part (`canvas:bg`; an image background is none); a GL CELL is a
// py_agent whose renderer runs its gl source here with `ctx.page.gl(ctx, source)`.
// `t` is the part's agent: `t.agent_id`, `t.call(payload)` (its own verbs),
// `t.on(fn)` (its events) and `t.bus` (the page bus). three is vendored and
// lazily imported.

/** A part as given: its function, or its gl source. null: empty or not a part, or
 *  the source does not compile (said on the console). */
export function glPart(part) {
  if (typeof part === "function") return part;
  if (typeof part !== "string" || part.trim() === "") return null;
  try {
    // eslint-disable-next-line @typescript-eslint/no-implied-eval
    return new Function("THREE", "scene", "t", "onFrame", "cleanup", part);
  } catch (e) {
    console.error("[gl] a source did not compile:", e);
    return null;
  }
}

const BASE_Z = 140;
const BASE_Y = 14;
const LOOK_Y = -2;

/** The world point under the viewport's middle, as the DOM world puts it: the canvas's box is where the world starts on screen (beside a sidebar it is not the viewport's left edge), so the GL camera follows the DOM world's offset. */
export function viewportMiddleInWorld(
  viewport,
  box,
  view,
) {
  return worldAt(viewport.width / 2, viewport.height / 2, box, view);
}

/** Keep `renderer`'s clear colour on the skin's page colour: set at once, set again whenever the
 *  skin's values change (a skin picked, the backdrop changed), and see-through while the page's
 *  background (`background`, its view-model; null: none) shows an image behind the GL canvas.
 *  Returns the stop. */
export function clearFollowsSkin(renderer, skin, background) {
  return effect(() => {
    const c = skin.values.value.get("color.page.bg");
    renderer.setClearColor(c.hex, background !== null && background.shown.value.image !== "" ? 0 : c.alpha);
  });
}

/** The page's ONE GL host, owned by the entrypoint: `ensure(opts)` makes it on the first call
 *  (a canvas that draws no GL part never loads three) and is the same one after; `now()` is it
 *  once made, else null. `make` is the host factory (a seam for tests). */
export function glOwner(skin, background, make = createGlHost) {
  let host = null;
  let making = null;
  return {
    ensure(opts) {
      making ??= make({ ...opts, skin, background }).then((h) => (host = h));
      return making;
    },
    now: () => host,
  };
}

/** The page's ONE GL scene. `opts`: {bg (the canvas element it draws on), camera() (the page's
 *  camera now: {z, ox, oy}), box() (the canvas pane's box), skin (the page's skin view-model: the
 *  clear colour), background (the page's background view-model: an image shown clears see-through)}. */
export async function createGlHost(opts) {
  const { bg, camera: cameraNow, box, skin, background } = opts;
  const THREE = await import("three");

  // ALPHA ON, for every skin (a context attribute, set once): under a native
  // backdrop the page's colour is transparent and the window's material shows.
  // THE BUFFER IS KEPT (#175): the loop skips frames (the clock ticks at 30 Hz, a canvas at
  // rest draws nothing) and counts on the last drawn frame staying on screen. WebKit (Safari,
  // the macOS app's view) may composite a frame that was not drawn from a cleared buffer when
  // it is not preserved: the background flickered there, never in Chrome.
  const renderer = new THREE.WebGLRenderer({ canvas: bg, antialias: false, alpha: true, preserveDrawingBuffer: true });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));

  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(60, 1, 0.1, 2000);

  // THE BUFFER IS THE BACKGROUND ELEMENT'S OWN BOX (#224), as the page lays it out (its CSS
  // box, the one the DOM world is laid out in): sized from the window instead, the buffer and
  // the camera's aspect are the window's, and wherever the element's box differs from it the
  // browser scales the buffer to the element: the background stretched (seen in Safari with an
  // agent viewed full). A size that did not change is not set again: setting it clears the
  // buffer, and the frame after it waits for the next tick.
  let shown = { w: 0, h: 0 };
  function fitBuffer() {
    const w = bg.clientWidth;
    const h = bg.clientHeight;
    if (w === shown.w && h === shown.h) return false;
    shown = { w, h };
    camera.aspect = w / h;
    renderer.setSize(w, h, false);
    return true;
  }
  fitBuffer();
  camera.position.set(0, BASE_Y, BASE_Z);
  camera.lookAt(0, LOOK_Y, 0);

  const views = new Map();
  const frameCbs = new Map();
  // something changed that the next frame must show: the camera, the size, a view
  let dirty = true;
  // the frame loop: 0 when stopped (nothing to draw); `wake` starts it again
  let raf = 0;
  function wake() {
    if (raf === 0) raf = requestAnimationFrame(frame);
  }
  // THE CLEAR COLOUR follows the skin and the background: set now, and again on each change, and
  // a frame is drawn with it: a clear not drawn is not seen (an image picked after a frame drawn
  // with an opaque clear stayed hidden behind that frame until something drew the next one)
  const stopClear = clearFollowsSkin(
    {
      setClearColor: (hex, alpha) => {
        renderer.setClearColor(hex, alpha);
        dirty = true;
        wake();
      },
    },
    skin,
    background,
  );

  function disposeObject3D(o) {
    o.traverse((n) => {
      if (n.geometry) {
        try {
          n.geometry.dispose();
        } catch {
          /* idempotent */
        }
      }
      const mats = Array.isArray(n.material) ? n.material : [n.material];
      for (const m of mats) {
        if (!m) continue;
        for (const k in m) {
          const v = m[k];
          if (v && v.isTexture) {
            try {
              v.dispose();
            } catch {
              /* idempotent */
            }
          }
        }
        try {
          m.dispose();
        } catch {
          /* idempotent */
        }
      }
    });
  }

  function mountPart(agentId, fn, t) {
    const group = new THREE.Group();
    scene.add(group);
    const cleanup = [];
    const cbs = new Set();
    frameCbs.set(agentId, cbs);
    try {
      fn(THREE, group, t, (cb, opt) => {
        const hz = typeof opt?.hz === "number" && opt.hz > 0 ? opt.hz : undefined;
        cbs.add({ fn: cb, hz, last: -Infinity });
      }, cleanup);
      const entry = { group, cleanup };
      views.set(agentId, entry);
      dirty = true;
      wake();
      return entry;
    } catch (e) {
      console.error("[gl] mount failed for", agentId, ":", e);
      for (const c of cleanup) {
        try {
          c();
        } catch {
          /* best effort */
        }
      }
      scene.remove(group);
      disposeObject3D(group);
      frameCbs.delete(agentId);
      return null;
    }
  }

  function teardown(agentId) {
    const entry = views.get(agentId);
    if (!entry) return;
    for (const fn of entry.cleanup) {
      try {
        fn();
      } catch (e) {
        console.error("[gl] cleanup raised:", e);
      }
    }
    scene.remove(entry.group);
    disposeObject3D(entry.group);
    views.delete(agentId);
    frameCbs.delete(agentId);
    dirty = true;
    wake(); // one more frame clears what it drew
  }

  function applyCamera() {
    dirty = true;
    wake();
    const fovRad = (camera.fov * Math.PI) / 180;
    const worldH = 2 * BASE_Z * Math.tan(fovRad / 2);
    const W = shown.w;
    const H = shown.h;
    const wpp = worldH / H;
    const view = cameraNow();
    const mid = viewportMiddleInWorld({ width: W, height: H }, box(), view);
    const lookX = (mid.x - W / 2) * wpp;
    const lookY = -(mid.y - H / 2) * wpp + LOOK_Y;
    camera.position.set(lookX, lookY + (BASE_Y - LOOK_Y), BASE_Z);
    camera.zoom = view.z;
    camera.updateProjectionMatrix();
    camera.lookAt(lookX, lookY, 0);
  }
  applyCamera();

  const start = performance.now();
  const drawn = []; // waiting for the next drawn frame
  function frame() {
    const time = (performance.now() - start) / 1000;
    // draw THIS frame? when something changed, a free-running view, a clock due,
    // or a caller waiting for a drawn frame
    let draw = dirty || drawn.length > 0;
    for (const cbs of frameCbs.values()) {
      for (const cb of cbs) if (cb.hz === undefined || time - cb.last >= 1 / cb.hz - 1e-3) draw = true;
    }
    if (draw) {
      for (const cbs of frameCbs.values()) {
        for (const cb of cbs) {
          cb.last = time;
          try {
            cb.fn(time);
          } catch (e) {
            console.error("[gl] onFrame raised:", e);
          }
        }
      }
      renderer.render(scene, camera);
      dirty = false;
      for (const r of drawn.splice(0)) r();
    }
    // NOTHING TO DRAW (no GL view — the background none, or an image): the last frame
    // just cleared the scene, and the loop STOPS — no GPU work for an empty
    // canvas; a view installed again starts it (`wake`). A frame not drawn costs
    // nothing: no draw, so the browser keeps the last one on screen.
    raf = views.size === 0 && !dirty ? 0 : requestAnimationFrame(frame);
  }
  wake(); // one loop only: applyCamera() above may have started it

  // the element's box changing (whatever changed it) is the resize
  const boxSeen = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => api.resize());

  const api = {
    hasView: (agentId) => views.has(agentId),
    installPart(key, part, t) {
      if (views.has(key)) teardown(key);
      const fn = glPart(part);
      if (fn !== null) mountPart(key, fn, t);
    },
    removeView(agentId) {
      teardown(agentId);
    },
    prune(keep) {
      for (const id of [...views.keys()]) if (!keep.has(id)) teardown(id);
    },
    applyCamera,
    rendered: () =>
      new Promise((res) => {
        drawn.push(res);
        wake();
      }),
    resize() {
      if (!fitBuffer()) return;
      applyCamera(); // marks the frame dirty
      // the resize cleared the buffer: it is drawn again NOW, not one composite later
      renderer.render(scene, camera);
    },
    dispose() {
      boxSeen?.disconnect();
      stopClear();
      cancelAnimationFrame(raf);
      for (const id of [...views.keys()]) teardown(id);
      try {
        renderer.dispose();
      } catch {
        /* best effort */
      }
    },
  };
  boxSeen?.observe(bg);
  return api;
}
