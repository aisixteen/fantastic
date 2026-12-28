import { ViewModel, batch, signal } from "../../client/vm.js";
import { AgentRoster } from "./agent_roster.js";

// THE PAGE'S FILES VIEW-MODEL (#1100): what the file trees and the previewers of ONE page share,
// owned by the page (`files_deps.js` holds it). The canvas hands its wiring over as `deps`.
//
//   inputs     selection (what the tree last selected), rev (the "draw again" count), the roster
//              (the canvas's agents, read through its own `reflect`), the previewers' reports
//              opened (the file opened from a chat or the file list, as the canvas says it, #1374)
//   commands   select, drawAll, renderAll, ensureRoster, rosterAgain, showing, back, openAmong
//   services   deps: hostAgents, hostRecords, reflectParent, cellsFor, isHidden, moveTo, view,
//              viewed, mac, open, fresh, freshIds, deleteAgent, mountAgentView, back, openAmong

/** The root of a record set: the first (by id) whose parent is not in it. */
export function rootOf(recs) {
  const ids = new Set(recs.map((r) => String(r["id"])));
  const roots = recs.filter((r) => typeof r["parent_id"] !== "string" || !ids.has(r["parent_id"])).map((r) => String(r["id"]));
  return roots.sort()[0] ?? "";
}

/** THE OPENED FILE'S BAR in its preview (#1374): its place among the files of the card it was opened from ("2 of 3",
 *  "" when it is alone) and the path before and after it. Null: `path` is not the opened file, so its preview shows no
 *  Back. `opened` is the canvas's (`canvas_state.js`, "a file opened"): {path, among, at}. */
export function navOf(opened, path) {
  if (opened === null || path === null || opened.path !== path) return null;
  const n = opened.among.length;
  return { label: n > 1 ? `${opened.at + 1} of ${n}` : "", prev: n > 1 && opened.at > 0 ? opened.among[opened.at - 1] : null, next: n > 1 && opened.at < n - 1 ? opened.among[opened.at + 1] : null };
}

export class FilesVM extends ViewModel {
  /** the tree's selection: {path, agent} or null; every following preview shows it */
  selection = signal(null);
  /** bumped whenever the trees draw again (the canvas changed, the roster answered) */
  rev = signal(0);
  /** the file opened, its place among its card's files and the line it was asked at ({path, among, at, line?}); null: none.
   *  Its preview draws Back and shows the line. */
  opened = signal(null);
  roster = null;
  deps;
  #shownBy = new Map();
  #lastIds = "";

  constructor(deps = null) {
    super();
    this.deps = deps;
  }

  /** The canvas's wiring (throws before the canvas is mounted). */
  need(who) {
    if (this.deps === null) throw new Error(`${who}: the canvas is not mounted`);
    return this.deps;
  }

  /** The page's one roster of the canvas's agents, started by whichever cell mounts first. */
  ensureRoster() {
    if (this.roster === null) {
      this.roster = new AgentRoster(() => this.need("roster").reflectParent(), () => this.drawAll());
      void this.roster.request();
    }
    return this.roster;
  }

  /** Reflect the canvas again (coalesced; a no-op before any cell is up). */
  rosterAgain() {
    void this.roster?.request();
  }

  /** The tree `from` selects `s`. */
  select(s) {
    this.selection.value = s;
  }

  /** Back from the opened file: the canvas shows what it showed before. */
  back() {
    this.need("back").back();
  }

  /** The file `path` of the opened file's card, in its place. */
  openAmong(path) {
    this.need("next").openAmong(path);
  }

  /** Previewer `cell` reports what it shows through `read`; the call returned stops it. */
  showing(cell, read) {
    this.#shownBy.set(cell, read);
    return () => {
      if (this.#shownBy.get(cell) === read) this.#shownBy.delete(cell);
    };
  }

  /** What every previewer shows now (the debug page hook's `open_files`, #922). */
  shown() {
    return [...this.#shownBy.values()].map((read) => read());
  }

  /** Draw every tree again from what it holds. */
  drawAll() {
    this.rev.value++;
  }

  /** The canvas says something changed: draw every tree again (decorations only, no
   *  re-listing), and reflect the canvas again when the set of cells changed. */
  renderAll() {
    batch(() => {
      if (this.deps !== null) {
        const ids = this.deps.hostRecords().map((r) => String(r["id"])).sort().join("\n");
        if (ids !== this.#lastIds) {
          this.#lastIds = ids;
          this.rosterAgain();
        }
      }
      this.drawAll();
    });
  }
}
