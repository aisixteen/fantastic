import { ViewModel, computed, signal } from "../../client/vm.js";

// THE PAGE'S BACKGROUND (#1100, MVVM; its agent #845): one view-model the entrypoint owns, drawn
// by `background_view.js` as a part of the ONE shared GL scene (`canvas:bg`). THE BACKGROUND AGENT
// (`background.tools`, the blueprint's `background`) holds the stock backgrounds and the one
// picked, and gives the source of the one drawn; this view-model shows what it says.
//
//   inputs     source (the agent's `source`: "" until it answers), web (the skin's backdrop is
//              the page's own: a native one shows the window's material, and no background is
//              drawn)
//   outputs    shown: {background: drawn | none, source}
//   commands   read() (the agent's reflect again: on its `agent_updated`), backdrop(web)
//   services   kernel (reflect, watch), id (the background agent's)

/** The background agent's id: the blueprint seeds it, the page addresses it by it. */
export const BACKGROUND_AGENT = "background";

/** What the background canvas draws: `drawn` (and its source) under a web backdrop once there is a source, else `none` (no source). */
export const bgOf = (web, source) => (web && source !== "" ? { background: "drawn", source } : { background: "none", source: "" });

/** The source of a background agent's reflect; null when the reply carries none. */
export const sourceOf = (reply) => (reply !== null && typeof reply === "object" && typeof reply["source"] === "string" ? reply["source"] : null);

export class BackgroundVM extends ViewModel {
  source = signal("");
  web = signal(true);
  shown = computed(() => bgOf(this.web.value, this.source.value));

  constructor({ kernel, id = BACKGROUND_AGENT }) {
    super();
    this.kernel = kernel;
    this.id = id;
    this.own(kernel.watch(id, (ev) => this.heard(ev)));
  }

  /** The agent's reflect, asked; resolves with null once taken, else why not (said in the console too). */
  read() {
    return this.kernel.reflect(this.id).then((r) => {
      const why = this.took(r);
      if (why !== null) console.error(`[background] ${why}`);
      return why;
    });
  }

  /** The agent's reflect: the source of the background it draws. */
  took(reply) {
    const source = sourceOf(reply);
    if (source === null) return `the background agent ${this.id} answered no source: ${JSON.stringify(reply?.error ?? reply)}`;
    this.source.value = source;
    return null;
  }

  /** The agent's own event: its record changed, so it is read again. */
  heard(ev) {
    if (ev?.type === "agent_updated") void this.read();
  }

  /** The skin's backdrop: true when the page paints its own. */
  backdrop(web) {
    this.web.value = web;
  }
}
