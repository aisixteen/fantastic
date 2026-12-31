// THE ROBOT'S SKINS, as data: one robot, whose parts grow and shrink and whose paint is mixed from the page's theme. A
// skin names a part it changes; every other is the generic one's. No colour is written here. A paint is a token of the
// page's skin (`bundles/skin/schema.js`), or a mix of two: [token, other token, how much of the other], or the hue of a
// token at a depth of its own: { hue: token, full: how strong, light: how light }.

/** The parts a skin adds to the robot of the icon, or changes of it. 0: the part is not there. */
export const PARTS = {
  // longer horns, a crest over the dome, a star on the forehead plate, a lamp there, a brim under it, rings around the eyes,
  // a heavy brow, a guard before the chin, a pen behind the ear
  horn: 1, crest: 0, badge: 0, lamp: 0, brim: 0, rings: 0, brow: 0, guard: 0, pen: 0,
};

/** The blue of the app's icon: the theme's own blue, as strong and as light as the icon has it. */
const blue = (full, light) => ({ hue: "color.status.info", full, light });

const PAINT = {
  // the helmet and the jaw; the forehead plate, the horns and the ear pads; what a skin adds; the visor; the back
  shell: blue(0.62, 0.516), trim: blue(0.64, 0.46), mark: ["color.face.e"], visor: blue(0.59, 0.73), back: blue(1, 0.645),
};

export const SKINS = {
  generic: { name: "Robot", parts: {}, paint: {} },
  // the one who leads: a crest and a star of gold
  lead: {
    name: "Commander", parts: { crest: 1, badge: 1 },
    paint: { shell: ["color.accent.deep", "color.face.b", 0.25], trim: ["color.accent.deep", "color.face.ink", 0.3], mark: ["color.status.gold"], visor: ["color.accent.deep", "color.face.e", 0.62], back: ["color.face.b", "color.accent.deep", 0.2] },
  },
  // the one who builds: a helmet of a builder's yellow, with a brim and a lamp
  worker: {
    name: "Worker", parts: { brim: 1, lamp: 1, horn: 0.7 },
    paint: { shell: ["color.status.warn", "color.face.e", 0.08], trim: ["color.status.warn", "color.face.ink", 0.3], mark: ["color.status.warn", "color.face.e", 0.3], visor: ["color.face.ink", "color.face.e", 0.5], back: ["color.face.c", "color.face.ink", 0.35] },
  },
  // the one who looks things up: rings around its eyes and long feelers
  scout: {
    name: "Scout", parts: { rings: 1, horn: 2.6 },
    paint: { shell: ["color.status.monitor", "color.face.ink", 0.3], trim: ["color.status.monitor", "color.face.ink", 0.5], mark: ["color.status.monitor", "color.face.e", 0.45], visor: ["color.status.monitor", "color.face.ink", 0.62], back: ["color.status.monitor", "color.face.c", 0.55] },
  },
  // the one who checks: a heavy brow and a guard before its chin
  guard: {
    name: "Guard", parts: { brow: 1, guard: 1, horn: 0.8 },
    paint: { shell: ["color.status.error", "color.face.ink", 0.32], trim: ["color.status.error", "color.face.ink", 0.55], mark: ["color.face.c", "color.face.ink", 0.3], visor: ["color.face.ink", "color.status.error", 0.42], back: ["color.face.d", "color.status.error", 0.3] },
  },
  // the one who writes: a pen behind its ear
  scribe: {
    name: "Scribe", parts: { pen: 1 },
    paint: { shell: ["color.face.d", "color.accent.deep-end", 0.35], trim: ["color.accent.deep-end", "color.face.ink", 0.25], mark: ["color.status.gold"], visor: ["color.accent.deep-end", "color.face.e", 0.6], back: ["color.face.a", "color.accent.deep-end", 0.12] },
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

/** The hue of colour `c`, `full` strong and `light` light (both from 0 to 1); a grey one stays grey. */
function toned(c, full, light) {
  const low = Math.min(...c), span = Math.max(...c) - low, reach = full * (1 - Math.abs(2 * light - 1));
  return c.map((v) => light + (span > 0 ? (v - low) / span - 0.5 : 0) * reach);
}

/** A mixed colour, [r, g, b] from 0 to 1; `colour(token)` reads one of the theme's. */
export function mixed(recipe, colour) {
  if (recipe.hue !== undefined) return toned(colour(recipe.hue), recipe.full, recipe.light);
  const [a, b, t = 0] = recipe;
  return b === undefined ? colour(a) : mix(colour(a), colour(b), t);
}
