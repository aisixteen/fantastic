// THE ROBOT'S SKINS, as data: one robot, whose parts grow and shrink and whose paint is mixed from the page's theme. A
// skin names a part it changes; every other is the generic one's. No colour is written here: each is a token of the
// page's skin (`bundles/skin/schema.js`), or a mix of two: [token, other token, how much of the other].

/** Every part of the generic robot. Sizes in heads; 0: the part is not there. */
export const PARTS = {
  headW: 0.8, headH: 0.62, headR: 0.34, jaw: 0,
  ears: 1, antenna: 0.42, twins: 0, crest: 0, hat: 0, lamp: 0, goggles: 0, brow: 0, badge: 0, pads: 0.75,
  eyeW: 1, eyeH: 1, eyeR: 1,
};

const PAINT = {
  shell: ["color.face.e", "color.text.primary", 0], trim: ["color.accent.deep", "color.face.ink", 0.35], mark: ["color.accent.base"],
  glass: ["color.face.ink", "color.page.bg", 0.2], back: ["color.accent.deep", "color.face.ink", 0.62],
};

export const SKINS = {
  generic: { name: "Robot", parts: {}, paint: {} },
  // the one who leads: a crest and a star of gold, broad shoulders
  lead: {
    name: "Commander",
    parts: { crest: 1, pads: 1.25, badge: 1, antenna: 0 },
    paint: { shell: ["color.face.b"], trim: ["color.status.gold", "color.face.e", 0.15], mark: ["color.status.gold"] },
  },
  // the one who builds: a hard hat with its lamp
  worker: {
    name: "Worker",
    parts: { hat: 1, lamp: 1, antenna: 0, headH: 0.58, pads: 0.95, ears: 1.1 },
    paint: { shell: ["color.face.c"], trim: ["color.status.warn", "color.face.e", 0.1], mark: ["color.status.warn"] },
  },
  // the one who looks things up: goggles and two long feelers
  scout: {
    name: "Scout",
    parts: { twins: 1, goggles: 1, antenna: 0, headW: 0.72, headH: 0.6, headR: 0.44, pads: 0.55, ears: 0.8, eyeR: 1.6, eyeH: 0.86, eyeW: 1.25 },
    paint: { shell: ["color.face.a"], trim: ["color.status.monitor", "color.face.ink", 0.25], mark: ["color.status.monitor"] },
  },
  // the one who checks: a heavy jaw and a low brow
  guard: {
    name: "Guard",
    parts: { jaw: 1, brow: 1, antenna: 0.2, headW: 0.84, headH: 0.56, headR: 0.2, pads: 1.4, ears: 1.15, eyeH: 0.7, eyeW: 1.35, eyeR: 0.5 },
    paint: { shell: ["color.face.c", "color.face.ink", 0.42], trim: ["color.status.error", "color.face.ink", 0.25], mark: ["color.status.error"] },
  },
  // the one who writes: a round head, soft and small
  scribe: {
    name: "Scribe",
    parts: { headW: 0.74, headH: 0.68, headR: 0.58, antenna: 0.44, ears: 0.7, pads: 0.5, eyeR: 1.5, eyeH: 1.12 },
    paint: { shell: ["color.face.d"], trim: ["color.accent.deep-end"], mark: ["color.face.d"] },
  },
};

/** The lights of the moods (`moods.js`, `glow`). */
export const LIGHTS = {
  calm: ["color.face.c", "color.face.e", 0.3], work: ["color.status.info", "color.face.c", 0.2], ask: ["color.status.warn", "color.face.d", 0.12],
  good: ["color.status.ok", "color.face.c", 0.15], bad: ["color.status.error"],
};

/** The paints, in the order the drawing takes them. */
export const PAINTS = Object.keys(PAINT);

/** The parts of skin `name`, each a number; a skin nobody made is the generic one. */
export const partsOf = (name) => ({ ...PARTS, ...(SKINS[name] ?? SKINS.generic).parts });

/** What the paints of skin `name` are mixed from. */
export const paintOf = (name) => ({ ...PAINT, ...(SKINS[name] ?? SKINS.generic).paint });

const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t);

/** A light must shine on dark glass whatever the theme: a dark ink of it is lifted, its hue kept. */
export function lit(c) {
  const top = Math.max(...c, 0.001);
  return top >= 0.95 ? c : mix(c.map((v) => v / top), [1, 1, 1], 0.18);
}

/** A mixed colour, [r, g, b] from 0 to 1; `colour(token)` reads one of the theme's. */
export function mixed([a, b, t = 0], colour) {
  return b === undefined ? colour(a) : mix(colour(a), colour(b), t);
}
