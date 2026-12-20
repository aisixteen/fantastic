import { ViewModel, batch, signal } from "../../client/vm.js";
import { AgentRoster } from "./agent_roster.js";

// THE PAGE'S FILES VIEW-MODEL (#1100): what the file trees and the previewers of ONE page share,
// owned by the page (`files_deps.js` holds it). The canvas hands its wiring over as `deps`.
//
//   inputs     selection (what the tree last selected), rev (the "draw again" count), the roster
//              (the canvas's agents, read through its own `reflect`), the previewers' reports
//   commands   select, drawAll, renderAll, ensureRoster, rosterAgain, showing
//   services   deps: hostAgents, hostRecords, reflectParent, cellsFor, isHidden, moveTo, view,
//              viewed, mac, open, fresh, freshIds, deleteAgent, mountAgentView

/** The root of a record set: the first (by id) whose parent is not in it. */
export function rootOf(recs) {
  const ids = new Set(recs.map((r) => String(r["id"])));
  const roots = recs.filter((r) => typeof r["parent_id"] !== "string" || !ids.has(r["parent_id"])).map((r) => String(r["id"]));
  return roots.sort()[0] ?? "";
}

export class FilesVM extends ViewModel {
  /** the tree's selection: {path, agent} or null; every following preview shows it */
  selection = signal(null);
  /** bumped whenever the trees draw again (the canvas changed, the roster answered) */
  rev = signal(0);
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
