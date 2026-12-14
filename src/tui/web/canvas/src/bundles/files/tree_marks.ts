import { rangeOf, toggled } from "./drag.ts";

// THE TREE'S MARKS, as state: what a click on a row does to the marked rows and the
// anchor, and what is left for the panel to do with the selection. Pure: no DOM.

/** The marked rows (keys) and the anchor a Shift-click's range starts at. */
export interface Marks {
  marks: string[];
  anchor: string | null;
}

/** What a click on a row asks for besides the new marks. */
export type ClickEffect = "none" | "select";

/**
 * The marks after a click on the row `key`: Shift with an anchor marks the range
 * over `order` (the rows as shown); ⌘/Ctrl (`focusClick`) toggles the row and moves the
 * anchor; a plain click marks the row alone, moves the anchor, and selects it.
 */
export function clicked(
  m: Marks,
  key: string,
  order: readonly string[],
  mods: { shift: boolean; focusClick: boolean },
): { next: Marks; effect: ClickEffect } {
  if (mods.shift && m.anchor !== null) return { next: { marks: rangeOf(order, m.anchor, key), anchor: m.anchor }, effect: "none" };
  if (mods.focusClick) return { next: { marks: toggled(m.marks, key), anchor: key }, effect: "none" };
  return { next: { marks: [key], anchor: key }, effect: "select" };
}

/** The marks when a drag starts on `key`: the marks stay when the row is among them, else the row alone. */
export function dragStarted(m: Marks, key: string): Marks {
  return m.marks.includes(key) ? m : { marks: [key], anchor: key };
}
