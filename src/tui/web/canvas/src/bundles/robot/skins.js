// THE ROBOT'S SKINS, as data: one robot, the one of the app's icon, in colours. A skin is a hue of the page's theme: a token
// of the page's skin (`bundles/skin/schema.js`), as strong and as light as the icon has its blue. No colour value is written
// here. A light is a token, or a mix of two: [token, other token, how much of the other].

/** The paints of the robot in the hue of `token`, each { hue: token, full: how strong, light: how light }. */
const of = (token) => {
  const at = (full, light) => ({ hue: token, full, light });
  // the helmet and the jaw; the forehead plate, the horns and the ear pads; the visor; the back
  return { shell: at(0.62, 0.516), trim: at(0.64, 0.46), visor: at(0.59, 0.73), back: at(1, 0.645) };
};

export const SKINS = {
  // the icon's own
  generic: of("color.status.info"),
  lead: of("color.accent.deep"),
  worker: of("color.status.warn"),
  scout: of("color.status.monitor"),
  guard: of("color.status.error"),
  scribe: of("color.face.d"),
};

/** The lights of the moods (`moods.js`, `glow`). */
export const LIGHTS = {
  calm: ["color.face.c", "color.face.e", 0.3], work: ["color.status.info", "color.face.c", 0.2], ask: ["color.status.warn", "color.face.d", 0.12],
  good: ["color.status.ok", "color.face.c", 0.15], bad: ["color.status.error"],
};

/** The paints, in the order the drawing takes them. */
export const PAINTS = Object.keys(SKINS.generic);

/** What the paints of skin `name` are mixed from; a skin nobody made is the generic one. */
export const paintOf = (name) => SKINS[Object.hasOwn(SKINS, name) ? name : "generic"];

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
