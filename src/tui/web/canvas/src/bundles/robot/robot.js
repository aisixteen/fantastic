// THE LIVING ROBOT OF A CHAT, on a page: `mountRobot(canvas, {skin, mood, of, told})` draws one into a canvas element and moves it.
//
//   feel(mood)    how the chat does (`moods.js`): it goes there from where it is
//   wear(skin)    which skin it has (`skins.js`): its paint turns
//   wake()        a person is near: one that fell asleep wakes
//   off()         it is gone
//   told(mood)    given with the options: each mood it comes to, by the chat or by itself (it falls asleep)
//   of            given with the options: the id of the chat it is the robot of. A chat has ONE robot, however many pictures
//                 of it the page shows: they move as one, and a new picture shows it in the middle of what it does
//   list          given with the options: the picture in the agents list. What the list says of the chat is so; the chat's
//                 own view only says it finer (`FINER`)
//   still         given with the options: it is one picture of its mood, and never moves
//
// ALL ROBOTS OF A PAGE SHARE ONE WebGL CONTEXT (a browser gives a page about sixteen) and one loop: each is drawn there
// and copied into its own canvas, which keeps its picture. The loop runs while a robot moves, at most `FPS` a second,
// and ends; until the next act there is a timer and nothing else. A robot out of sight, a page in the background: nothing
// at all. A person who asked for less motion sees one still picture of each mood. Without WebGL there is no robot:
// its canvas stays hidden.

import { cssName } from "../skin/schema.js";
import { FINER, MOODS } from "./moods.js";
import { Rig } from "./rig.js";
import { COLOURS, FRAGMENT, JOINTS, VERTEX } from "./shader.js";
import { LIGHTS, PAINTS, lit, mixed, paintOf } from "./skins.js";

const FPS = 30;
/** The pixels of a drawing for one of the page's: it is copied smaller, so its edges are smooth. */
const FINE = 2;

/** The drawing: a WebGL context of its own size, `paint(pose, px)` draws one robot and returns its canvas; null without WebGL 2. */
function painter() {
  const canvas = document.createElement("canvas");
  const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false, powerPreference: "low-power" });
  if (gl === null) return null;
  const program = gl.createProgram();
  [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]].forEach(([kind, text]) => {
    const s = gl.createShader(kind);
    gl.shaderSource(s, text);
    gl.compileShader(s);
    gl.attachShader(program, s);
  });
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    console.error("[robot] its drawing does not compile:", gl.getProgramInfoLog(program), ...gl.getAttachedShaders(program).map((s) => gl.getShaderInfoLog(s)));
    return null;
  }
  gl.useProgram(program);
  const at = Object.fromEntries(["size", "J", "C"].map((n) => [n, gl.getUniformLocation(program, n)]));
  return {
    lost: () => gl.isContextLost(),
    free: () => gl.getExtension("WEBGL_lose_context")?.loseContext(),
    paint(pose, px) {
      if (canvas.height !== px) canvas.width = canvas.height = px;
      gl.viewport(0, 0, px, px);
      gl.uniform1f(at.size, px);
      gl.uniform1fv(at.J, JOINTS.map((k) => pose[k]));
      gl.uniform3fv(at.C, pose.paints.slice(0, COLOURS * 3));
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      return canvas;
    },
  };
}

/** The colours of the page's skin: token -> [r, g, b] from 0 to 1, as the browser reads them, each read once. */
export function theme() {
  const c = document.createElement("canvas");
  c.width = c.height = 1;
  const pen = c.getContext("2d", { willReadFrequently: true }), style = getComputedStyle(document.documentElement), read = new Map();
  return (token) => {
    if (read.has(token)) return read.get(token);
    pen.fillStyle = "gray";
    pen.fillStyle = style.getPropertyValue(cssName(token)).trim();
    pen.fillRect(0, 0, 1, 1);
    read.set(token, [...pen.getImageData(0, 0, 1, 1).data.slice(0, 3)].map((v) => v / 255));
    return read.get(token);
  };
}

/** The page's one stage. */
class Stage {
  robots = new Set();
  paints = null;
  colour = null;
  frame = 0;
  timer = 0;
  last = 0;
  broken = false;

  constructor() {
    this.calm = matchMedia("(prefers-reduced-motion: reduce)");
    this.calm.addEventListener("change", () => this.run());
    document.addEventListener("visibilitychange", () => this.run());
    // the page's skin changed: every robot is painted anew, from the colours it has
    new MutationObserver(() => {
      this.colour = null;
      this.lives().forEach((l) => { l.dressed = false; });
      this.run();
    }).observe(document.documentElement, { attributes: true, attributeFilter: ["data-skin", "data-backdrop"] });
    this.eyes = new IntersectionObserver((seen) => {
      seen.forEach(({ target, isIntersecting }) => {
        target.robot.seen = isIntersecting;
        // one whose picture left the page is gone; back in the page, it is told something and comes again
        if (!target.isConnected) this.remove(target.robot);
      });
      this.run();
    });
    // its size is told, never asked for: a question in the middle of a frame would lay the page out then
    this.sizes = new ResizeObserver((all) => {
      all.forEach((s) => { s.target.robot.wide = s.contentRect.width; });
      // one that comes beside another of its chat is there before the page is drawn
      all.forEach((s) => s.target.robot.come(this));
      this.run();
    });
  }

  add(robot) {
    if (this.robots.has(robot)) return;
    this.robots.add(robot);
    robot.life.pictures.add(robot);
    robot.life.heard();
    robot.canvas.robot = robot;
    this.eyes.observe(robot.canvas);
    this.sizes.observe(robot.canvas);
  }

  /** The last one gone gives the context back. */
  remove(robot) {
    this.robots.delete(robot);
    robot.life.left(robot);
    this.eyes.unobserve(robot.canvas);
    this.sizes.unobserve(robot.canvas);
    if (this.robots.size > 0) return;
    this.paints?.free();
    this.paints = null;
    this.stop();
  }

  /** Who stands in the pictures, each once. */
  lives(pictures = this.robots) {
    return [...new Set([...pictures].map((r) => r.life))];
  }

  stop() {
    cancelAnimationFrame(this.frame);
    clearTimeout(this.timer);
    this.frame = this.timer = 0;
  }

  /** Something changed: a frame comes, if anyone sees it. */
  run() {
    if (this.frame !== 0) return;
    // the time they stood still went by for them too
    if (this.timer !== 0) this.lives().forEach((l) => { l.rig.t += (performance.now() - this.last) / 1000; });
    this.stop();
    if (document.hidden || this.broken) return;
    this.last = performance.now();
    this.frame = requestAnimationFrame((now) => this.tick(now));
  }

  tick(now) {
    const dt = (now - this.last) / 1000;
    this.frame = requestAnimationFrame((t) => this.tick(t));
    if (dt > 0 && dt < 1 / FPS - 0.004) return;
    this.last = now;
    const shown = [...this.robots].filter((r) => r.seen);
    const lives = this.lives(shown);
    lives.forEach((l) => l.go(this, Math.max(dt, 0), this.calm.matches));
    shown.forEach((r) => r.draw(this));
    if (!this.broken && lives.some((l) => l.more)) return;
    this.stop();
    const rest = Math.min(Infinity, ...lives.map((l) => (l.still ? Infinity : l.rig.rest())));
    if (rest < Infinity) this.timer = setTimeout(() => this.run(), rest * 1000);
  }

  /** Robot `pose` drawn `px` wide; null: this browser draws none. A context the browser took is made anew. */
  picture(pose, px) {
    if (this.paints === null || this.paints.lost()) this.paints = painter();
    this.broken = this.paints === null;
    return this.broken ? null : this.paints.paint(pose, px);
  }
}

let stage = null;

/** THE ONE ROBOT OF A CHAT: its rig, moved once a frame for all its pictures. */
class Life {
  pictures = new Set();
  dressed = false;
  fresh = true;
  // it moves on after this frame; the frames it was drawn for, counted: a picture of an older one is drawn again
  more = false;
  at = 0;
  soon = 0;
  constructor(id, mood, skin, still) {
    this.id = id;
    this.still = still;
    this.skin = skin;
    // the mood the chat is in: the rig may have gone on from it by itself
    this.asked = mood;
    this.rig = new Rig(Math.random, mood);
  }

  left(picture) {
    this.pictures.delete(picture);
    if (this.pictures.size > 0) return void this.heard();
    clearTimeout(this.soon);
    if (lives.get(this.id) === this) lives.delete(this.id);
  }

  /** What its pictures were told of the chat, as one: the list's word, or the finer one of the chat's own view. */
  heard() {
    const all = [...this.pictures], list = all.findLast((p) => p.list), view = all.findLast((p) => !p.list);
    if (!list && !view) return;
    const finer = list && view && (FINER[list.mood] ?? []).includes(view.mood);
    this.wear((list ?? view).skin);
    this.ask(list && !finer ? list.mood : view.mood);
  }

  ask(next) {
    if (next === this.asked) return;
    this.asked = next;
    clearTimeout(this.soon);
    const come = () => {
      // back where it is before it left: it just goes on
      if (this.rig.mood === next) return;
      this.feel(next);
      stage.run();
    };
    // between two steps of its work a chat is something else for a moment (over, before its call is known)
    const { after } = MOODS[next];
    if (after === undefined) come();
    else this.soon = setTimeout(come, after * 1000);
  }

  feel(mood, softly) {
    this.rig.feel(mood, softly);
    this.dressed = false;
    this.tell();
  }

  tell() {
    this.pictures.forEach((p) => p.told(this.rig.mood));
  }

  wear(skin) {
    if (skin === this.skin) return;
    this.skin = skin;
    this.dressed = false;
    stage.run();
  }

  wake() {
    if (this.rig.mood === "asleep") this.feel(this.asked, true);
    else if (this.rig.mood === this.asked) this.rig.again();
    stage.run();
  }

  /** The paints of its skin, in the page's `colour`s, and the light of its mood. Only in a frame of its own: the
   *  colours are asked of the browser, which lays the page out for it, and a chat in the middle of a change would
   *  lose its place. */
  dress(colour) {
    this.dressed = true;
    const paint = paintOf(this.skin);
    this.rig.wear([...PAINTS.map((p) => mixed(paint[p], colour)), lit(mixed(LIGHTS[MOODS[this.rig.mood].glow], colour))]);
  }

  /** One frame, `dt` seconds after the last. */
  go(on, dt, calm) {
    const { rig } = this, was = rig.mood, told = !this.dressed || this.fresh;
    rig.calm = calm || this.still;
    on.colour ??= theme();
    if (!this.dressed) this.dress(on.colour);
    // the first picture: it stands there as it is
    if (this.fresh) rig.snap();
    this.fresh = false;
    const moved = this.more;
    this.more = rig.step(this.still ? 0 : dt) && !rig.calm;
    if (rig.mood !== was) {
      this.dress(on.colour);
      this.tell();
    }
    if (rig.calm) rig.snap();
    // it stands as it was last drawn, while another one moves
    if (this.more || moved || told || rig.mood !== was) this.at++;
  }
}

/** The chats' robots on this page, by the chat's id. */
const lives = new Map();

/** One picture of a robot. */
class Robot {
  seen = false;
  wide = 0;
  // the frame of its robot it shows
  at = -1;
  constructor(canvas, { skin, mood, told, still, of, list }) {
    Object.assign(this, { canvas, skin, mood, told, list });
    this.pen = canvas.getContext("2d");
    this.life = (still ? undefined : lives.get(of)) ?? new Life(of, mood, skin, still);
    if (!still && of !== undefined) lives.set(of, this.life);
    told(this.life.rig.mood);
  }

  /** Its first picture, when its robot stands in another one already. */
  come(on) {
    if (this.at === -1 && !this.life.fresh && this.life.dressed) this.draw(on);
  }

  draw(on) {
    const { canvas, life } = this, px = Math.round(this.wide * FINE);
    if (this.at === life.at && canvas.height === px) return;
    const from = px > 0 ? on.picture(life.rig.pose(), px) : null;
    canvas.classList.toggle("none", on.broken);
    if (from === null) return;
    this.at = life.at;
    if (canvas.height !== px) canvas.width = canvas.height = px;
    this.pen.drawImage(from, 0, 0);
  }
}

/** The robot of `canvas` (see above); one that does nothing where there is no canvas to draw on. */
export function mountRobot(canvas, { skin = "generic", mood = "idle", still = false, of, list = false, told = () => {} } = {}) {
  if (typeof canvas.getContext !== "function") return { feel() {}, wear() {}, wake() {}, off() {} };
  stage ??= new Stage();
  const robot = new Robot(canvas, { skin, mood, told, still, of, list });
  stage.add(robot);
  // one that left the page and is told something comes back to its chat's robot, which may be another by now
  const again = () => {
    if (stage.robots.has(robot)) return;
    if (!still && of !== undefined) {
      if (!lives.has(of)) lives.set(of, robot.life);
      robot.life = lives.get(of);
      robot.at = -1;
    }
    stage.add(robot);
  };
  return {
    feel(next) {
      robot.mood = next;
      again();
      robot.life.heard();
    },
    wear(next) {
      robot.skin = next;
      robot.life.heard();
    },
    wake: () => robot.life.wake(),
    off: () => stage.remove(robot),
  };
}
