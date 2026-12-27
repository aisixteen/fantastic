import { FilesVM } from "./files_vm.js";

// THE PAGE'S ONE FilesVM (`files_vm.js`), and what the canvas calls on it. The canvas hands its
// wiring over at mount (`setFilesDeps`); the file trees and the previewers take the view-model
// through `filesVM`. The page hook reads `filesShown`.

/** Whether an agent's cells are ALL hidden (#133): it runs, and no cell shows it.
 *  An agent with no cell at all is not hidden — it is simply not shown. */
export function allHidden(cells, isHidden) {
  return cells.length > 0 && cells.every(isHidden);
}

let page = null;
const current = () => (page ??= new FilesVM());

/** The canvas hands its wiring over, at mount. */
export function setFilesDeps(d) {
  page?.dispose();
  page = new FilesVM(d);
}

/** The page's view-model; `who` is named when the canvas is not mounted. */
export function filesVM(who) {
  current().need(who);
  return page;
}

/** Previewer `cell` reports what it shows through `read`; the call returned stops it. */
export const showing = (cell, read) => current().showing(cell, read);

/** What every previewer shows now. */
export const filesShown = () => current().shown();

/** The canvas says something changed: draw every tree again. */
export const renderFileTrees = () => current().renderAll();

/** The canvas says which file is opened (#1374): its preview draws Back, and its place among its card's files. */
export const fileOpened = (o) => {
  current().opened.value = o;
};
