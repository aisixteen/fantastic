import STOCK from "./list.js";

// THE BACKGROUNDS, by name (#845): the ONE list of every background, embedded in the page.
// `list.js` holds the light (drawn by css in the skin's colours, #1366), one shared prelude, the stock scenes (a program body and its colour sets:
// 4 hex, field, line, mid, accent), the plain shaders (a whole program each) and the images (a
// file of the page's, fetched and drawn by css behind the page: no GL, nothing drawn after it
// loads). A scene in a set is named `<scene>-<set>` (`isoline-ember`) and its source is
// `const SET = <colours>; ` + prelude + body; a shader and an image are named by themselves. The
// background agent (`background.tools`) reads its names from the same file and its record picks
// one; the page draws the background named here.
// `list.js` is a module (`export default {…};`, the object written as JSON), not a JSON import:
// `import … with { type: "json" }` needs Safari 17.2, and the app runs from macOS 14.0.

/** Every background, in order: {name, note, light} (css, the skin's colours), {name, note, source} (a GL program) or {name, note, image} (the
 *  URL of an image file of the page's); the first is drawn when the agent's record picks none. */
export const BACKGROUNDS = [
  ...STOCK.lights.map((l) => ({ name: l.name, note: l.note, light: true })),
  ...STOCK.stock.flatMap((scene) =>
    scene.sets.map((set) => ({ name: `${scene.name}-${set.name}`, note: scene.note, source: `const SET = ${JSON.stringify(set.colors)}; ` + STOCK.prelude + scene.body })),
  ),
  ...STOCK.shaders.map((s) => ({ name: s.name, note: s.note, source: s.source })),
  ...STOCK.images.map((i) => ({ name: i.name, note: i.note, image: new URL(i.file, import.meta.url).href })),
];

/** The background drawn when the agent's record picks none: the first. */
export const DEFAULT_BACKGROUND = BACKGROUNDS[0].name;

/** The background `name` ({name, note, light}, {name, note, source} or {name, note, image}); null when there is none by that name. */
export const named = (name) => BACKGROUNDS.find((b) => b.name === name) ?? null;
