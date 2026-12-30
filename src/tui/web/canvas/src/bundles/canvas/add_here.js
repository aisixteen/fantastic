// THE END OF A PHONE'S COLUMNS (#1366): where a cell is added on a page with no lists; a wide page shows it nowhere, it
// has the bare canvas. A DOM binder: which press adds is `canvas_state.js` `addsAt`.

import { addsAt } from "./canvas_state.js";

/** The parts this draws. */
export const PARTS = ["add-here"];

/** The button after the columns in `host`, on a page with no lists (`lists`); `add(x, y)` opens the popup at the press. */
export function addHere(host, lists, add) {
  if (lists) return;
  const el = document.createElement("button");
  el.className = "dock-add";
  el.dataset.part = "add-here";
  el.type = "button";
  el.textContent = "Double-tap here to add something";
  el.addEventListener("click", (e) => {
    if (addsAt(e.detail)) add(e.clientX, e.clientY);
  });
  host.appendChild(el);
}
