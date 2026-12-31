// THE BACKGROUND AGENT'S renderer (`export function mount(ctx)`, #1463): the backgrounds it lists, by name, and the one
// in use marked. A press picks one: its name goes into the agent's record, and the page, which follows the agent, draws
// it. No scene is run for a preview: names and notes only.
//
// The list and the pick are the agent's reflect; the name in use when the record picks none is the page's own rule
// (`background_vm.js`). A stock scene in its colour sets is one card, a button for each set.
import { el, empty, mountView, section } from "@fantastic/client/agent_view.js";
import { PICK_CSS, PickVM, inUse, pickButton, pickHead } from "@fantastic/client/pick_view.js";
import { pickedOf } from "@fantastic/backgrounds/background_vm.js";

// pure

/** The scene of a background named `<scene>-<colour set>`. */
const sceneOf = (name) => name.slice(0, Math.max(0, name.lastIndexOf("-")));

/** The list as cards, in its order: neighbours of one scene and one note are one card, a `set` for each; any other
 *  background is a card of its own, its `set` "". */
export function cardsOf(list) {
  const cards = [];
  for (const { name, note } of list) {
    const last = cards.at(-1);
    const scene = sceneOf(name);
    if (last !== undefined && scene !== "" && last.scene === scene && last.note === note) last.names.push(name);
    else cards.push({ scene, note, names: [name] });
  }
  return cards.map(({ scene, note, names }) =>
    names.length === 1 ? { title: names[0], note, choices: [{ name: names[0], set: "" }] } : { title: scene, note, choices: names.map((name) => ({ name, set: name.slice(scene.length + 1) })) },
  );
}

/** What the view shows of the background agent's reflect. */
export function backgroundShape(r) {
  const list = (Array.isArray(r["list"]) ? r["list"] : []).filter((b) => typeof b?.name === "string").map((b) => ({ name: b.name, note: typeof b.note === "string" ? b.note : "" }));
  const used = pickedOf(r) ?? "";
  return { picked: typeof r["background"] === "string" ? r["background"] : "", used, note: list.find((b) => b.name === used)?.note ?? "", count: list.length, cards: cardsOf(list) };
}

// end pure

export class BackgroundViewVM extends PickVM {
  constructor(ctx) {
    super(ctx, { field: "background", shape: backgroundShape });
  }
}

export function draw(s, vm) {
  const card = (c) => {
    const [first] = c.choices;
    const used = c.choices.find((k) => k.name === s.used);
    const text = (...more) =>
      el("span", { class: "pk-text" }, el("span", { class: "pk-line" }, el("span", { class: "pk-name" }, c.title), used === undefined ? null : inUse(used.name, s)), el("span", { class: "pk-note" }, c.note), ...more);
    if (first.set === "") return pickButton(first.name, s, vm, "pk-card", text());
    return el("div", { class: "pk-card", role: "group", "aria-label": c.title }, text(el("span", { class: "pk-chips" }, c.choices.map((k) => pickButton(k.name, s, vm, "pk-chip", k.set)))));
  };
  return [
    ...pickHead(s, vm),
    section({ key: "backgrounds", title: "Backgrounds", count: s.count }, s.count === 0 ? empty("This agent lists no background.") : el("div", { class: "pk-grid" }, s.cards.map(card))),
  ];
}

export const mount = (ctx) => mountView(ctx, new BackgroundViewVM(ctx), draw, PICK_CSS);
