import { skinNow } from "../skin/apply.ts";
import type { ColorValue } from "../skin/tokens.ts";
import { worldAt } from "../files/drag.ts";
import type { ViewPose } from "../files/drag.ts";

// The canvas WebGL host: ONE shared THREE renderer/scene/camera (locked to the
// canvas pan/zoom) hosting one THREE.Group per GL part. A part is a gl SOURCE
// (text, run as new Function(THREE, scene, t, onFrame, cleanup)) or a function
// taking the same five arguments; `scene` is the part's own group, so a part is
// disposed and remade in place without touching the others. The canvas's
// background is one part (the canvas state's `bg.source`); a GL CELL is a
// py_agent whose renderer runs its gl source here with `ctx.page.gl(ctx, source)`.
// `t` is the part's agent: `t.agent_id`, `t.call(payload)` (its `web_call`),
// `t.on(fn)` (its events) and `t.bus` (the page bus). three is vendored and
// lazily imported.

/** A part's code: a renderer's own function (a gl source compiles to one). */
export type GlPart = (three: unknown, scene: unknown, t: unknown, onFrame: (cb: (time: number) => void, opt?: { hz?: number }) => void, cleanup: Array<() => void>) => void;

/** A part as given: its function, or its gl source. null: empty or not a part, or
 *  the source does not compile (said on the console). */
export function glPart(part: GlPart | string): GlPart | null {
  if (typeof part === "function") return part;
  if (typeof part !== "string" || part.trim() === "") return null;
  try {
    // eslint-disable-next-line @typescript-eslint/no-implied-eval
    return new Function("THREE", "scene", "t", "onFrame", "cleanup", part) as GlPart;
  } catch (e) {
    console.error("[gl] a source did not compile:", e);
    return null;
  }
}

export interface GlHost {
  /** part `key` (the background, a renderer's): its function or its gl source, with
   *  its own `t`; a part already under `key` is torn down first */
  installPart(key: string, part: GlPart | string, t: Record<string, unknown>): void;
  removeView(agentId: string): void;
  hasView(agentId: string): boolean;
  /** remove every GL view whose id isn't in `keep`. */
  prune(keep: Set<string>): void;
  applyCamera(): void;
  /** resolves once the next frame is drawn (a just-installed view's shaders
   *  compile in it) */
  rendered(): Promise<void>;
  resize(): void;
  dispose(): void;
}

interface ViewEntry {
  group: unknown; // THREE.Group
  cleanup: Array<() => void>;
}

const BASE_Z = 140;
const BASE_Y = 14;
const LOOK_Y = -2;

/** The world point under the viewport's middle, as the DOM world puts it: the canvas's box is where the world starts on screen (beside a sidebar it is not the viewport's left edge), so the GL camera follows the DOM world's offset. */
export function viewportMiddleInWorld(
  viewport: { width: number; height: number },
  box: { left: number; top: number },
  view: ViewPose,
): { x: number; y: number } {
  return worldAt(viewport.width / 2, viewport.height / 2, box, view);
}

export async function createGlHost(opts: {
  bg: HTMLCanvasElement;
  view: { z: number; ox: number; oy: number };
  /** the canvas element's box, read at each camera change: the world starts at its top-left corner */
  box: () => { left: number; top: number };
}): Promise<GlHost> {
  const { bg, view, box } = opts;
  const THREE = (await import("three")) as Record<string, unknown> & {
    WebGLRenderer: new (o: unknown) => any;
    Scene: new () => any;
    PerspectiveCamera: new (...a: number[]) => any;
    Group: new () => any;
  };

  // ALPHA ON, for every skin (a context attribute, set once): under a native
  // backdrop the page's colour is transparent and the window's material shows
  const renderer = new THREE.WebGLRenderer({ canvas: bg, antialias: false, alpha: true });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
  const clearFromSkin = (): void => {
    const c = skinNow().skin.values.get("color.page.bg") as ColorValue;
    renderer.setClearColor(c.hex, c.alpha);
  };
  clearFromSkin();
  renderer.setSize(window.innerWidth, window.innerHeight, false);

  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(60, window.innerWidth / window.innerHeight, 0.1, 2000);
  camera.position.set(0, BASE_Y, BASE_Z);
  camera.lookAt(0, LOOK_Y, 0);

  const views = new Map<string, ViewEntry>();
  // A view's per-frame callbacks. `hz` absent: every frame (a GL cell animating
  // freely — the frame is drawn each time); `hz` given: a CLOCK ticked at most
  // that often (a background drifting slowly) — DRAWN ONLY WHEN DUE (owner
  // 2026-10-12: the empty canvas held the GPU at 20→70% repainting near-identical
  // frames), and on any frame drawn anyway (a pan, a zoom) so it stays current.
  interface FrameCb { fn: (t: number) => void; hz?: number; last: number }
  const frameCbs = new Map<string, Set<FrameCb>>();
  // something changed that the next frame must show: the camera, the size, a view
  let dirty = true;
  // the frame loop: 0 when stopped (nothing to draw); `wake` starts it again
  let raf = 0;
  function wake(): void {
    if (raf === 0) raf = requestAnimationFrame(frame);
  }

  function disposeObject3D(o: any): void {
    o.traverse((n: any) => {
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

  function mountPart(agentId: string, fn: GlPart, t: Record<string, unknown>): ViewEntry | null {
    const group = new THREE.Group();
    scene.add(group);
    const cleanup: Array<() => void> = [];
    const cbs = new Set<FrameCb>();
    frameCbs.set(agentId, cbs);
    try {
      fn(THREE, group, t, (cb, opt) => {
        const hz = typeof opt?.hz === "number" && opt.hz > 0 ? opt.hz : undefined;
        cbs.add({ fn: cb, hz, last: -Infinity });
      }, cleanup);
      const entry: ViewEntry = { group, cleanup };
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

  function teardown(agentId: string): void {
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

  function applyCamera(): void {
    dirty = true;
    wake();
    const fovRad = (camera.fov * Math.PI) / 180;
    const worldH = 2 * BASE_Z * Math.tan(fovRad / 2);
    const W = window.innerWidth;
    const H = window.innerHeight;
    const wpp = worldH / H;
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
  const drawn: Array<() => void> = []; // waiting for the next drawn frame
  function frame(): void {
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
    // NOTHING TO DRAW (no GL view — the background set to none): the last frame
    // just cleared the scene, and the loop STOPS — no GPU work for an empty
    // canvas; a view installed again starts it (`wake`). A frame not drawn costs
    // nothing: no draw, so the browser keeps the last one on screen.
    raf = views.size === 0 && !dirty ? 0 : requestAnimationFrame(frame);
  }
  wake(); // one loop only: applyCamera() above may have started it

  const api: GlHost = {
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
      new Promise<void>((res) => {
        drawn.push(res);
        wake();
      }),
    resize() {
      camera.aspect = window.innerWidth / window.innerHeight;
      renderer.setSize(window.innerWidth, window.innerHeight, false);
      applyCamera(); // marks the frame dirty
    },
    dispose() {
      cancelAnimationFrame(raf);
      for (const id of [...views.keys()]) teardown(id);
      try {
        renderer.dispose();
      } catch {
        /* best effort */
      }
    },
  };
  return api;
}
