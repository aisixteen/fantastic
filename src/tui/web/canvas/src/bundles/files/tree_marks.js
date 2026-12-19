import { rangeOf, toggled } from "./drag.js";

// THE TREE'S MARKS, as state: what a click on a row does to the marked rows and the
// anchor, and what is left for the panel to do with the selection. Pure: no DOM.

/**
 * The marks after a click on the row `key`: Shift with an anchor marks the range
 * over `order` (the rows as shown); ⌘/Ctrl (`focusClick`) toggles the row and moves the
 * anchor; a plain click marks the row alone, moves the anchor, and selects it.
 */
export function clicked(
  m,
  key,
  order,
  mods,
) {
  if (mods.shift && m.anchor !== null) return { next: { marks: rangeOf(order, m.anchor, key), anchor: m.anchor }, effect: "none" };
  if (mods.focusClick) return { next: { marks: toggled(m.marks, key), anchor: key }, effect: "none" };
  return { next: { marks: [key], anchor: key }, effect: "select" };
}

/** The marks when a drag starts on `key`: the marks stay when the row is among them, else the row alone. */
export function dragStarted(m, key) {
  return m.marks.includes(key) ? m : { marks: [key], anchor: key };
}
