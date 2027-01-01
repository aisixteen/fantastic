// THE ROBOT'S MOODS: what each one looks like, as data. A mood is a pose (the joints that are not at their rest), the
// swings that go on while it lasts, and the little acts it does now and then. No clock and no drawing in here:
// `rig.js` moves the robot from any pose to the mood's.
//
//   pose     joint -> value; a joint it leaves out is at rest (`REST`)
//   glow     which of the theme's lights its eyes and visor have (`skins.js`, `LIGHTS`)
//   live     it moves all the time (an agent at work); else it is still between two acts
//   enter    the act it comes with
//   after    how many seconds the chat is so before the robot shows it: a shorter one is not worth a face
//   acts     the acts it picks from: [name, weight]
//   every    seconds between two acts, from and to
//   slow     after how many seconds the acts come six times rarer
//   still    after how many seconds they end: nothing is drawn any more
//   then     [mood, seconds]: what it turns into by itself
//   label    what it is called, for a reader that sees no picture

/** Every joint, at rest. Angles in radians, lengths in heads. */
export const REST = {
  yaw: 0, pitch: 0, roll: 0, x: 0, y: 0, lean: 0,
  // the eyes: where they look, how far open, and their shape (joy: an arc, cross: an x, odd: one wider than the other); the
  // lids: how much of them the upper and the lower one hide, tilt: the upper one hangs outward (under 0) or inward
  eyeX: 0, eyeY: 0, open: 1, big: 1, joy: 0, cross: 0, odd: 0, lid: 0, low: 0, tilt: 0,
  // the jaw plate, how far it is down; the horns: how long, and how far they lean outward; the ear pads, how far they stand off
  jaw: 0, horns: 1, splay: 0, pads: 0,
  // the forehead plate, how far it is down over the eyes
  shield: 0,
  // how bright: its eyes, the visor, the tips of the horns, the light behind it
  eyes: 1, visor: 0.3, tips: 0, halo: 0.25,
  // how far each swing goes: the jaw talks, the eyes read lines or search, a light runs along the visor, the head nods or
  // sways, sparks fly, the tips pulse, it trembles
  talk: 0, read: 0, search: 0, scan: 0, nod: 0, sway: 0, sparks: 0, pulse: 0, shake: 0,
};

export const MOODS = {
  asleep: {
    pose: { pitch: 0.3, roll: 0.12, y: -0.05, open: 0.06, horns: 0.55, splay: 0.35, eyes: 0.6, visor: 0, halo: 0.04 },
    glow: "calm", label: "asleep",
  },
  idle: {
    pose: {}, glow: "calm", label: "idle",
    acts: [["blink", 6], ["blinks", 2], ["glance", 4], ["tilt", 2], ["wiggle", 2], ["perk", 2], ["peek", 1]], every: [4, 10], slow: 40, then: ["asleep", 90],
  },
  done: {
    pose: { joy: 1, big: 1.12, pitch: -0.07, horns: 1.35, visor: 0.45, halo: 0.45, tips: 0.6 },
    glow: "good", label: "done", enter: "hop", after: 0.7,
    acts: [["blink", 3], ["glance", 2], ["wiggle", 2], ["hum", 3], ["tilt", 2]], every: [5, 11], slow: 40, then: ["asleep", 90],
  },
  listening: {
    pose: { roll: 0.17, pitch: 0.12, yaw: 0.16, eyeX: 0.45, eyeY: -0.55, big: 1.12, pads: 1, horns: 1.2 },
    glow: "calm", label: "you are writing", acts: [["blink", 6], ["blinks", 1], ["dip", 3]], every: [3, 7], slow: 40, still: 300,
  },
  reading: {
    pose: { pitch: 0.2, eyeY: -0.5, lid: 0.45, visor: 0.4, read: 1, halo: 0.35 },
    glow: "work", live: true, label: "reading", enter: "blink", acts: [["blink", 1]], every: [1.5, 3], then: ["thinking", 3],
  },
  thinking: {
    pose: { pitch: -0.15, roll: -0.13, yaw: -0.2, eyeX: -0.4, eyeY: 0.6, big: 0.82, odd: -1.6, low: 0.12, scan: 1, search: 1, sway: 0.7, pulse: 1, tips: 0.8, visor: 0.3, halo: 0.45 },
    glow: "work", live: true, label: "thinking", acts: [["blink", 4], ["glance", 1], ["ponder", 2]], every: [1.8, 4],
  },
  writing: {
    pose: { jaw: 0.45, talk: 1, low: 0.3, nod: 0.6, visor: 0.5, halo: 0.6, tips: 0.4, lean: 0.05 },
    glow: "work", live: true, label: "writing", after: 0.15, enter: "blink", acts: [["blink", 5], ["stress", 3], ["glance", 1], ["tilt", 1]], every: [1.4, 3.6],
  },
  tools: {
    pose: { shield: 1, pitch: 0.17, yaw: 0.2, eyeX: 0.25, eyeY: -0.35, low: 0.1, pads: 0.7, sparks: 1, nod: 0.25, visor: 0.35, halo: 0.2 },
    glow: "work", live: true, label: "using tools", after: 0.2, acts: [["blink", 2], ["strain", 3], ["check", 2]], every: [1.2, 3],
  },
  waiting: {
    pose: { yaw: 0.46, roll: 0.05, eyeX: 0.7, lid: 0.22, visor: 0.3, halo: 0.3 },
    glow: "work", label: "waiting", after: 0.2, acts: [["blink", 5], ["lookback", 4], ["hum", 2], ["wiggle", 2]], every: [3.5, 8], slow: 40, still: 600,
  },
  asks: {
    pose: { lean: 0.17, roll: 0.16, pitch: -0.05, big: 1.14, odd: 1.3, horns: 1.7, splay: 0.12, tips: 1, visor: 0.55, halo: 0.75 },
    glow: "ask", label: "asks you", enter: "hey", acts: [["blink", 4], ["hey", 4], ["tilt2", 3]], every: [3, 7], slow: 40, still: 600,
  },
  retrying: {
    pose: { roll: -0.15, eyeY: 0.1, lid: 0.36, tilt: -0.55, search: 0.7, pulse: 1, tips: 0.6, horns: 0.8, splay: 0.3, visor: 0.4, halo: 0.5 },
    glow: "ask", live: true, label: "trying again", enter: "shake", acts: [["blink", 3], ["shake", 2]], every: [1.6, 3.5],
  },
  failed: {
    pose: { pitch: 0.17, roll: -0.15, y: -0.05, cross: 1, horns: 0.6, splay: 0.6, visor: 0.12, halo: 0.55 },
    glow: "bad", label: "failed", enter: "jolt", acts: [["twitch", 3], ["sigh", 2]], every: [4, 9], still: 90,
  },
};

/** THE ACTS: steps [at (seconds), what is added to the pose from then on]; the last one ends it (it adds nothing).
 *  `$` in a step is one side, picked anew each time: 1 or -1. */
export const ACTS = {
  blink: [[0, { open: -1.2 }], [0.11, {}]],
  blinks: [[0, { open: -1.2 }], [0.1, {}], [0.24, { open: -1.2 }], [0.34, {}]],
  glance: [[0, { eyeX: "$0.8", open: -0.15 }], [0.16, { eyeX: "$0.8", yaw: "$0.26" }], [0.95, { open: -1.2 }], [1.05, {}]],
  tilt: [[0, { roll: "$0.2", big: 0.1 }], [0.8, { roll: "$0.2", big: 0.1, open: -1.2 }], [0.9, { roll: "$0.2" }], [1.3, {}]],
  tilt2: [[0, { roll: -0.3 }], [0.7, { roll: -0.3, open: -1.2 }], [0.8, { roll: -0.3 }], [1.4, {}]],
  wiggle: [[0, { x: 0.05, roll: 0.09 }], [0.12, { x: -0.05, roll: -0.09 }], [0.24, { x: 0.03, roll: 0.05 }], [0.36, {}]],
  hum: [[0, { y: 0.05, roll: 0.07, low: 0.25 }], [0.28, { y: -0.03, roll: -0.07, low: 0.25 }], [0.56, { y: 0.05, roll: 0.07, low: 0.25 }], [0.84, {}]],
  perk: [[0, { horns: 0.5, pads: 0.8 }], [0.16, { horns: -0.1 }], [0.3, { horns: 0.5, pads: 0.8 }], [0.5, {}]],
  peek: [[0, { lean: 0.22, big: 0.15, pitch: 0.05 }], [0.7, { lean: 0.22, open: -1.2 }], [0.82, { lean: 0.22 }], [1.1, {}]],
  dip: [[0, { pitch: 0.12 }], [0.18, {}], [0.36, { pitch: 0.12 }], [0.54, {}]],
  hop: [[0, { y: -0.12, open: -0.3 }], [0.12, { y: 0.13, pitch: -0.12, horns: 0.5 }], [0.34, { y: -0.05 }], [0.46, { y: 0.1, roll: 0.1 }], [0.62, {}]],
  ponder: [[0, { yaw: 0.34, eyeX: 0.65, roll: 0.16 }], [1.5, {}]],
  stress: [[0, { pitch: 0.14, big: 0.12, y: -0.03 }], [0.16, { pitch: -0.05, y: 0.04 }], [0.32, {}]],
  strain: [[0, { pitch: 0.12, lean: 0.08, open: -0.4, pads: 0.6 }], [0.7, {}]],
  check: [[0, { shield: -1, pitch: -0.2, open: 0.25, sparks: -1, yaw: -0.15 }], [0.65, { shield: -1, pitch: -0.2, sparks: -1, open: -1.2 }], [0.76, {}]],
  lookback: [[0, { yaw: -0.36, eyeX: -0.45, open: -0.2 }], [0.9, { yaw: -0.36, eyeX: -0.45, open: -1.2 }], [1.0, {}]],
  hey: [[0, { y: 0.08, horns: 0.4, big: 0.12 }], [0.14, { y: -0.04, roll: -0.1 }], [0.28, { y: 0.07, horns: 0.4, big: 0.12 }], [0.42, {}]],
  shake: [[0, { yaw: 0.26 }], [0.13, { yaw: -0.26 }], [0.26, { yaw: 0.2 }], [0.39, { yaw: -0.12 }], [0.5, {}]],
  jolt: [[0, { shake: 1, horns: 0.8, y: 0.08, lean: -0.12, big: 0.25, halo: 0.5 }], [0.4, { shake: 0.4 }], [0.6, {}]],
  twitch: [[0, { shake: 0.6, eyes: -0.6, halo: -0.3 }], [0.1, { eyes: 0.1 }], [0.18, { shake: 0.4, eyes: -0.6 }], [0.28, {}]],
  sigh: [[0, { y: 0.05, pitch: -0.06 }], [0.5, { y: -0.05, pitch: 0.1 }], [1.1, {}]],
};

/** What the chat's own view may say where the agents list says less: the list's mood -> the finer ones of it. */
export const FINER = {
  idle: ["listening", "reading", "tools", "waiting"],
  done: ["listening", "reading", "tools", "waiting"],
  thinking: ["reading", "tools", "waiting"],
  writing: ["thinking"],
  waiting: ["reading", "tools"],
};

/** THE MOOD OF A CHAT, from what its view already shows: `head` is the chat's own head (`state`, `phase`), `calls` its calls
 *  whose reply is out ({verb}), `jobs` how many jobs of its own run, `part` the part of the running answer
 *  that is drawn now ("thinking", "text"; "": none yet), `draft` the person's unsent words. Each mood has its signal here; none is guessed from a name. */
export function moodOf({ state, phase, calls = [], jobs = 0, part = "", queued = 0, draft = "" }) {
  if (state === "asks") return "asks";
  if (phase === "retrying") return "retrying";
  // the model's thought streams too: what is drawn says which it is
  if (phase === "streaming") return part === "thinking" ? "thinking" : "writing";
  // the request is out and nothing came yet: it reads
  if (phase === "thinking") return part === "" ? "reading" : "thinking";
  if (queued > 0) return "reading";
  // only messages to other agents are out: it waits for them
  if (calls.length > 0) return calls.every((c) => c.verb === "send") ? "waiting" : "tools";
  // replies are out, and the calls they answer are not read yet
  if (state === "working") return "waiting";
  if (state === "failed") return "failed";
  if (draft.trim() !== "") return "listening";
  if (jobs > 0) return "waiting";
  return state === "done" ? "done" : "idle";
}
