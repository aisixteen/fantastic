import STOCK from "./list.js";

// THE BACKGROUNDS, by name (#845): the ONE list of every background's source, embedded in the page.
// `list.js` holds one shared prelude, the stock scenes (a program body and its colour sets:
// 4 hex, field, line, mid, accent) and the plain shaders (a whole program each). A scene in a
// set is named `<scene>-<set>` (`isoline-ember`) and its source is `const SET = <colours>; ` +
// prelude + body; a shader is named by itself. The background agent (`background.tools`) reads its
// names from the same file and its record picks one; the page draws the source named here.
// `list.js` is a module (`export default {…};`, the object written as JSON), not a JSON import:
// `import … with { type: "json" }` needs Safari 17.2, and the app runs from macOS 14.0.

/** Every background, in order: {name, note, source}; the first is drawn when the agent's record picks none. */
export const BACKGROUNDS = [
  ...STOCK.stock.flatMap((scene) =>
    scene.sets.map((set) => ({ name: `${scene.name}-${set.name}`, note: scene.note, source: `const SET = ${JSON.stringify(set.colors)}; ` + STOCK.prelude + scene.body })),
  ),
  ...STOCK.shaders.map((s) => ({ name: s.name, note: s.note, source: s.source })),
];

/** The background drawn when the agent's record picks none: the first. */
export const DEFAULT_BACKGROUND = BACKGROUNDS[0].name;

/** The source of the background `name`; null when there is none by that name. */
export const sourceNamed = (name) => BACKGROUNDS.find((b) => b.name === name)?.source ?? null;
