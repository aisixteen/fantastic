import { ViewModel, computed, signal } from "../../client/vm.js";
import { readAgain } from "../../client/ws.js";
import { DEFAULT_BACKGROUND, named } from "./stock.js";

// THE PAGE'S BACKGROUND (#1100, MVVM; its agent #845): one view-model the entrypoint owns, drawn
// by `background_view.js`: a GL program as a part of the ONE shared GL scene (`canvas:bg`), an image
// by css on the background canvas (no GL part). THE BACKGROUND AGENT
// (`background.tools`, the one the opened canvas's record names as `background_id`, #920) holds the name picked; the source of each
// name is the page's one embedded list (`stock.js`).
//
//   inputs     name (the agent's pick: "" until it answers), web (the skin's backdrop is the
//              page's own: a native one shows the window's material, and no background is drawn)
//   outputs    shown: {background: drawn | none, source, image, light}
//   commands   read() (the agent's reflect again: on its `agent_updated` and on each reconnect; a
//              read the socket cut off, or a draining kernel refused, keeps what is drawn),
//              backdrop(web)
//   services   kernel (reflect, watch), id (the background agent's; null: none, nothing drawn)

/** What the background canvas draws: under a web backdrop, once there is a background (`b`, a list
 *  entry), `drawn` with its GL source, its image URL or the skin's own light; else `none`. */
export const bgOf = (web, b) =>
  web && b !== null
    ? { background: "drawn", source: b.source ?? "", image: b.image ?? "", light: b.light === true }
    : { background: "none", source: "", image: "", light: false };

/** The name a background agent's reflect picks (none: the default); null when the reply is none. */
export function pickedOf(reply) {
  if (reply === null || typeof reply !== "object" || typeof reply["error"] === "string") return null;
  return typeof reply["background"] === "string" ? reply["background"] : DEFAULT_BACKGROUND;
}

export class BackgroundVM extends ViewModel {
  name = signal("");
  web = signal(true);
  picked = computed(() => (this.name.value === "" ? null : named(this.name.value)));
  shown = computed(() => bgOf(this.web.value, this.picked.value));

  constructor({ kernel, id }) {
    super();
    this.kernel = kernel;
    this.id = id ?? null;
    if (this.id !== null) this.own(kernel.watch(this.id, (ev) => this.heard(ev)));
  }

  /** The agent's reflect, asked; resolves with null once taken, else why not (said in the console too).
   *  With no agent (the canvas names no `background_id`) nothing is drawn and none is asked. */
  read() {
    if (this.id === null) return Promise.resolve("the canvas names no background (`background_id`)");
    return this.kernel.reflect(this.id).then((r) => {
      const why = this.took(r);
      if (why !== null) console.error(`[background] ${why}`);
      return why;
    });
  }

  /** The agent's reflect: the name it picks. A name the page's list lacks is said, and the one drawn stays. */
  took(reply) {
    if (readAgain(reply)) {
      // the socket dropped before the agent answered, or the kernel is shutting down (the socket
      // drops next): the reconnect reads it again; the background drawn stays
      console.warn(`[background] the background agent ${this.id} was not reached (${reply["error"]}); reading it again on reconnect`);
      return null;
    }
    const name = pickedOf(reply);
    if (name === null) return `the background agent ${this.id} answered no pick: ${JSON.stringify(reply?.error ?? reply)}`;
    if (named(name) === null) return `no background ${name} in the page's list`;
    this.name.value = name;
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
