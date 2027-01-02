import { theme } from "../robot/robot.js";
import { VERTEX, fragmentOf } from "./flow_shader.js";

// THE MOVING LIGHT: the skin's own colours travel slowly over the page (`flow_shader.js`, by night a drawing of its own), on a canvas of its own behind
// the page's background canvas. Cheap on purpose: a small drawing the browser makes as large as the page, FPS times a
// second. Nothing is drawn while the page is not seen; a person who asked for less motion gets one still picture; a
// browser that would draw it without a graphics chip gets none, and the css light stays.

export const FPS = 24;
/** The drawing's widest side: the light has no edges, so it is small. */
export const WIDEST = 960;
/** The skin's colours the drawing takes, in its order. */
export const COLOURS = ["color.page.bg", "color.light.a", "color.light.b", "color.light.c", "color.light.d"];

/** The size of the drawing for a page of `w` x `h`: half of it, at most WIDEST. */
export function sizeOf(w, h) {
  const k = Math.min(0.5, WIDEST / Math.max(w, h, 1));
  return [Math.max(1, Math.round(w * k)), Math.max(1, Math.round(h * k))];
}

function programOf(gl, fragment) {
  const program = gl.createProgram();
  [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, fragment]].forEach(([kind, text]) => {
    const s = gl.createShader(kind);
    gl.shaderSource(s, text);
    gl.compileShader(s);
    gl.attachShader(program, s);
  });
  gl.linkProgram(program);
  if (gl.getProgramParameter(program, gl.LINK_STATUS)) return program;
  console.error("[background] the moving light does not compile:", gl.getProgramInfoLog(program), ...gl.getAttachedShaders(program).map((s) => gl.getShaderInfoLog(s)));
  return null;
}

/** The moving light, put before `el`; the way to take it out, or null where it cannot be drawn. `gone` is told when the
 *  browser took its graphics away. */
export function mountFlow(el, gone) {
  const canvas = document.createElement("canvas");
  const gl = canvas.getContext?.("webgl2", { alpha: false, antialias: false, depth: false, stencil: false, powerPreference: "low-power", failIfMajorPerformanceCaveat: true }) ?? null;
  const nowOf = () => fragmentOf(document.documentElement.dataset["skin"]);
  let drawn = nowOf(), program = gl && programOf(gl, drawn);
  if (!program) return null;
  canvas.className = "bg-flow";
  canvas.setAttribute("aria-hidden", "true");
  el.before(canvas);
  let size, clock, colours;
  const use = () => {
    gl.useProgram(program);
    [size, clock, colours] = ["size", "t", "C"].map((n) => gl.getUniformLocation(program, n));
  };
  use();
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  // each opening of the page finds the light somewhere else on its way
  const since = (Date.now() / 1000) % 5000;
  let frame = 0, timer = 0;
  const paint = (now) => {
    const [w, h] = sizeOf(innerWidth, innerHeight);
    if (canvas.width !== w || canvas.height !== h) [canvas.width, canvas.height] = [w, h];
    gl.viewport(0, 0, w, h);
    gl.uniform2f(size, w, h);
    gl.uniform1f(clock, since + now / 1000);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
  const stop = () => {
    cancelAnimationFrame(frame);
    clearTimeout(timer);
  };
  const step = (now) => {
    paint(now);
    if (!calm.matches) timer = setTimeout(() => (frame = requestAnimationFrame(step)), 1000 / FPS - 8);
  };
  const run = () => {
    stop();
    if (!document.hidden) frame = requestAnimationFrame(step);
  };
  const dress = () => {
    const wanted = nowOf(), next = wanted === drawn ? null : programOf(gl, wanted);
    if (next !== null) {
      gl.deleteProgram(program);
      [drawn, program] = [wanted, next];
      use();
    }
    const of = theme();
    gl.uniform3fv(colours, COLOURS.flatMap(of));
    run();
  };
  const skin = new MutationObserver(dress);
  skin.observe(document.documentElement, { attributes: true, attributeFilter: ["data-skin", "data-backdrop"] });
  document.addEventListener("visibilitychange", run);
  addEventListener("resize", run);
  calm.addEventListener("change", run);
  let out = false;
  const off = () => {
    out = true;
    stop();
    skin.disconnect();
    document.removeEventListener("visibilitychange", run);
    removeEventListener("resize", run);
    calm.removeEventListener("change", run);
    canvas.remove();
  };
  canvas.addEventListener("webglcontextlost", () => {
    // taken out by the page: its graphics were given back, and another background is drawn
    if (out) return;
    off();
    gone();
  });
  dress();
  return () => {
    off();
    gl.getExtension("WEBGL_lose_context")?.loseContext();
  };
}
