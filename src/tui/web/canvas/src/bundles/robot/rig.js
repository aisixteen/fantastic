// THE ROBOT'S RIG: its joints, moved. Every joint is a spring with a place and a speed of its own: a change of the mood,
// of the skin or of the theme only moves where the springs pull, so whatever comes, and in the middle of whatever else,
// the robot goes on from where it is. Pure: the time that passed and the dice come in, numbers go out.

import { ACTS, MOODS, REST } from "./moods.js";
import { PARTS } from "./skins.js";

/** How stiff a joint is and how much it is held back (1: no swing past its place). */
const SOFT = { w: 11, z: 0.75 };
const SPRING = {
  open: { w: 42, z: 1 }, eyeX: { w: 24, z: 0.85 }, eyeY: { w: 24, z: 0.85 }, big: { w: 18, z: 0.6 },
  joy: { w: 14, z: 1 }, cross: { w: 14, z: 1 }, scan: { w: 12, z: 1 }, talk: { w: 12, z: 1 },
  lid: { w: 20, z: 1 }, low: { w: 18, z: 1 }, tilt: { w: 14, z: 0.8 }, jaw: { w: 20, z: 0.6 }, pads: { w: 20, z: 0.5 },
  y: { w: 20, z: 0.5 }, x: { w: 22, z: 0.7 }, shake: { w: 20, z: 1 },
  eyes: { w: 14, z: 1 }, visor: { w: 9, z: 1 }, tips: { w: 9, z: 1 }, halo: { w: 6, z: 1 }, shield: { w: 13, z: 0.72 }, horns: { w: 18, z: 0.4 }, splay: { w: 14, z: 0.4 },
};
// what swings goes in and out without a jolt
["read", "search", "nod", "sway", "sparks", "pulse"].forEach((k) => { SPRING[k] = { w: 9, z: 1 }; });
/** The horns follow the head late and swing on. */
const WHIP = { w: 24, z: 0.2 };
const PAINT = { w: 7, z: 1 };

const JOINTS = Object.keys(REST);
/** Under this a spring stands. */
const STILL = 0.006;
/** The longest step the springs take at once, and the longest pause they are told of. */
const STEP = 1 / 120, PAUSE = 0.1;

const spring = (at) => ({ at, v: 0, to: at });
function pull(s, k, dt) {
  s.v += (k.w * k.w * (s.to - s.at) - 2 * k.z * k.w * s.v) * dt;
  s.at += s.v * dt;
}
const stands = (s) => Math.abs(s.to - s.at) < STILL && Math.abs(s.v) < STILL * 12;

/** An act's value for one side: "$0.8" is 0.8 to that side. */
const sided = (v, side) => (typeof v === "string" ? Number(v.slice(1)) * side : v);

export class Rig {
  mood = "idle";
  // the seconds the mood lasts, and until its next act; the act going on ({steps, t, side}); the time of the swings
  t = 0;
  next = 0;
  act = null;
  clock = 0;
  /** No acts: for a person who asked for less motion. */
  calm = false;

  /** `dice()`: a number from 0 to 1. */
  constructor(dice = Math.random, mood = "idle") {
    this.dice = dice;
    this.joints = Object.fromEntries(JOINTS.map((k) => [k, spring(REST[k])]));
    this.parts = Object.fromEntries(Object.keys(PARTS).map((k) => [k, spring(PARTS[k])]));
    this.whip = [spring(0), spring(0)];
    this.paints = [];
    this.feel(mood);
    this.snap();
  }

  /** The mood is `mood` from now on; `softly`: without the act it comes with. */
  feel(mood, softly = false) {
    this.mood = mood;
    this.t = 0;
    this.act = null;
    const { enter } = MOODS[mood];
    if (enter !== undefined && !softly) this.does(enter);
    this.#plan();
    this.#aim();
  }

  /** The mood begins anew, with what it does already: its rest is put off. */
  again() {
    this.t = 0;
    this.#plan();
  }

  /** It does act `name` now, in place of the one it does. */
  does(name) {
    this.act = { steps: ACTS[name], t: 0, side: this.dice() < 0.5 ? -1 : 1 };
  }

  /** The parts and the paints it is to have: numbers by part, [r, g, b] by paint. */
  wear(parts, paints) {
    Object.keys(this.parts).forEach((k) => { this.parts[k].to = parts[k]; });
    paints.flat().forEach((v, i) => {
      if (this.paints[i] === undefined) this.paints[i] = spring(v);
      this.paints[i].to = v;
    });
  }

  /** Every spring at its place, no act: the still picture of the mood. */
  snap() {
    this.act = null;
    this.#aim();
    this.#springs().forEach((s) => { s.at = s.to; s.v = 0; });
  }

  /** `dt` seconds pass. Returns whether it moves still. */
  step(dt) {
    let left = Math.min(dt, PAUSE);
    this.t += dt;
    const { then } = MOODS[this.mood];
    if (then !== undefined && this.t >= then[1]) this.feel(then[0]);
    if (this.act === null && this.t >= this.next) {
      this.#pick();
      this.#plan();
    }
    if (this.act !== null) {
      this.act.t += Math.min(dt, PAUSE);
      if (this.act.t > this.act.steps[this.act.steps.length - 1][0]) this.act = null;
    }
    this.#aim();
    while (left > 0) {
      const d = Math.min(left, STEP);
      this.#move(d);
      left -= d;
    }
    return this.moving();
  }

  moving() {
    return MOODS[this.mood].live === true || this.act !== null || !this.#springs().every(stands);
  }

  /** The seconds until something happens by itself (an act, another mood); Infinity: nothing does. */
  rest() {
    const { then } = MOODS[this.mood];
    return Math.max(0, Math.min(this.next, then === undefined ? Infinity : then[1]) - this.t);
  }

  /** What the drawing takes: every joint with its swings laid on, the parts, the paints in a row. */
  pose() {
    const j = Object.fromEntries(JOINTS.map((k) => [k, this.joints[k].at]));
    const c = this.clock, s = Math.sin;
    const jolt = s(c * 71) * 0.6 + s(c * 113) * 0.4;
    // a line read from left to right, and back to the next in no time
    const line = (c * 0.95) % 1, along = line < 0.8 ? line / 0.8 : 1 - (line - 0.8) / 0.2;
    return {
      ...j,
      yaw: j.yaw + j.sway * 0.05 * s(c * 1.3) + j.read * 0.05 * (along - 0.5) + j.shake * 0.05 * jolt,
      pitch: j.pitch + j.nod * 0.045 * s(c * 7.1) + j.sway * 0.03 * s(c * 0.9),
      roll: j.roll + j.sway * 0.045 * s(c * 1.05) + j.nod * 0.025 * s(c * 3.55) + j.shake * 0.05 * s(c * 97),
      x: j.x + j.shake * 0.035 * jolt + j.sparks * 0.006 * s(c * 60),
      y: j.y + j.nod * 0.018 * s(c * 7.1 + 1),
      eyeX: j.eyeX + j.read * (along * 1.5 - 0.75) + j.search * 0.32 * s(c * 1.7) * s(c * 0.6 + 1),
      eyeY: j.eyeY + j.search * 0.15 * s(c * 1.1),
      tips: Math.max(0, j.tips + j.pulse * 0.45 * s(c * 5.2)),
      // the jaw goes in syllables: a few, a breath, a few
      jaw: j.jaw + j.talk * 0.55 * s(c * 15.5) * (0.55 + 0.45 * s(c * 4.1)) * Math.min(1, 1.2 + s(c * 1.9)),
      // sparks come in showers
      spark: j.sparks * Math.max(0, 0.55 + 0.45 * s(c * 2.3)) * (0.45 + 0.55 * Math.abs(s(c * 43) * s(c * 29))),
      whipX: this.whip[0].at, whipZ: this.whip[1].at, clock: c,
      parts: Object.fromEntries(Object.entries(this.parts).map(([k, p]) => [k, p.at])),
      paints: this.paints.map((p) => p.at),
    };
  }

  #springs() {
    return [...Object.values(this.joints), ...Object.values(this.parts), ...this.whip, ...this.paints];
  }

  #move(dt) {
    this.clock += dt;
    JOINTS.forEach((k) => pull(this.joints[k], SPRING[k] ?? SOFT, dt));
    Object.values(this.parts).forEach((p) => pull(p, SOFT, dt));
    this.paints.forEach((p) => pull(p, PAINT, dt));
    const v = (k) => this.joints[k].v;
    const bend = (n) => Math.max(-0.6, Math.min(0.6, n));
    this.whip[0].to = bend(-0.09 * v("yaw") + 0.12 * v("roll") - 0.2 * v("x"));
    this.whip[1].to = bend(-0.12 * v("pitch") - 0.12 * v("lean"));
    this.whip.forEach((w) => pull(w, WHIP, dt));
  }

  // where every joint is pulled: the mood's pose, with the act's step on it
  #aim() {
    const pose = MOODS[this.mood].pose;
    let add = {}, side = 1;
    if (this.act !== null) {
      side = this.act.side;
      this.act.steps.forEach(([at, what]) => { if (at <= this.act.t) add = what; });
    }
    JOINTS.forEach((k) => { this.joints[k].to = (pose[k] ?? REST[k]) + sided(add[k] ?? 0, side); });
  }

  #plan() {
    const { every, slow = Infinity, still = Infinity } = MOODS[this.mood];
    if (every === undefined || this.calm) return void (this.next = Infinity);
    const wait = every[0] + (every[1] - every[0]) * this.dice();
    this.next = this.t + wait * (this.t >= slow ? 6 : 1);
    if (this.next > still) this.next = Infinity;
  }

  #pick() {
    const { acts } = MOODS[this.mood];
    let n = this.dice() * acts.reduce((sum, a) => sum + a[1], 0);
    const [name] = acts.find((a) => (n -= a[1]) < 0) ?? acts[0];
    this.does(name);
  }
}
