import { ViewModel, batch, computed, signal, untracked } from "../../client/vm.js";
import { readAgain } from "../../client/ws.js";
import { backdropNow } from "../shell.js";
import { STOCK_SKINS } from "./stock.js";
import { compileSkin } from "./tokens.js";

// THE PAGE'S SKIN (#1100, MVVM; its agent #845): one view-model the entrypoint owns, read by
// every view that needs a resolved value (the terminals' theme and font, the GL clear colour) and
// drawn by `skin_view.js` as ONE <style id="fantastic-skin"> holding `:root { --fc-…: …; }`, which
// every view's CSS reads. THE SKIN AGENT (`skin.tools`, the one the opened canvas's record names
// as `skin_id`, #920) holds the stock skins and the name picked; this view-model shows what it says.
//
//   inputs     stock (the agent's stock skins: {name, note, tokens}), name, skin (the compiled
//              skin shown); set by the agent's reflect (`took`) and by `pick`
//   outputs    text (the token block), backdrop (web | native), colorScheme, values
//   commands   read() (the agent's reflect again: on its `agent_updated` and on each reconnect; a
//              read the socket cut off, or a draining kernel refused, draws the backdrop's stock
//              skin from the page's own copy when none is shown yet, and the next read corrects
//              it), pick(name): the skin
//              named, from the stock list, compiled; a name the list does not hold, or a skin
//              that does not compile, is refused (said, and the skin shown stays)
//              turn(): the day skin for the night one, or back, written into the agent's record as any pick is
//   services   kernel (reflect, watch, call), id (the skin agent's), backdrop (this tab's: web or native)

/** The stock skin each backdrop shows when the agent's record picks none. */
export const DEFAULT_SKINS = { web: "dark", native: "glass" };

/** The browser's own widgets (scrollbars, form controls) follow the skin: only `day` is light. */
export const colorSchemeOf = (name) => (name === "day" ? "light" : "dark");

/** What the day and night switch wears next: the other of the two; from any other skin, the one of the other light. */
export const turnedFrom = (name) => (colorSchemeOf(name) === "light" ? "night" : "day");

/** The stock list of a skin agent's reflect (entries without a name or tokens left out); null when the reply is none. */
export function stockOf(reply) {
  if (reply === null || typeof reply !== "object" || typeof reply["error"] === "string" || !Array.isArray(reply["stock"])) return null;
  return reply["stock"].filter((s) => s !== null && typeof s === "object" && typeof s.name === "string" && s.tokens !== null && typeof s.tokens === "object");
}

/** The skin a skin agent's reflect shows in this tab: the one its record picks, else the stock one of the tab's `backdrop`. */
export const shownSkin = (reply, backdrop = backdropNow()) => (typeof reply["skin"] === "string" ? reply["skin"] : DEFAULT_SKINS[backdrop]);

export class SkinVM extends ViewModel {
  stock = signal([]);
  name = signal("");
  skin = signal(null);
  text = computed(() => this.skin.value?.text ?? "");
  backdrop = computed(() => this.skin.value?.backdrop ?? "web");
  values = computed(() => this.skin.value?.values ?? new Map());
  colorScheme = computed(() => colorSchemeOf(this.name.value));

  constructor({ kernel, id, backdrop = "web" }) {
    super();
    this.kernel = kernel;
    this.id = id;
    this.tab = backdrop;
    this.own(kernel.watch(id, (ev) => this.heard(ev)));
  }

  /** The agent's reflect, asked; resolves with null once shown, else why not (said in the console too). */
  read() {
    return this.kernel.reflect(this.id).then((r) => {
      const why = this.took(r);
      if (why !== null) console.error(`[skin] ${why}`);
      return why;
    });
  }

  /** The agent's reflect: its stock list, and the skin its record picks (none: this tab's backdrop's). */
  took(reply) {
    if (readAgain(reply)) {
      // the socket dropped before the agent answered, or the kernel is shutting down (the socket
      // drops next): the reconnect reads it again; until then the backdrop's stock skin from the
      // page's own copy (a skin shown stays)
      console.warn(`[skin] the skin agent ${this.id} was not reached (${reply["error"]}); reading it again on reconnect`);
      if (untracked(() => this.skin.value) !== null) return null;
      this.stock.value = STOCK_SKINS;
      return this.pick(DEFAULT_SKINS[this.tab]);
    }
    const stock = stockOf(reply);
    if (stock === null) return `the skin agent ${this.id} answered no stock list: ${JSON.stringify(reply?.error ?? reply)}`;
    this.stock.value = stock;
    return this.pick(shownSkin(reply, this.tab));
  }

  /** The agent's own event: its record changed, so it is read again. */
  heard(ev) {
    if (ev?.type === "agent_updated") void this.read();
  }

  /** DAY FOR NIGHT, or back: the agent's record picks the other, and the page wears it on the agent's own event. Resolves
   *  with null once written, else why not. */
  turn() {
    const skin = turnedFrom(untracked(() => this.name.value));
    return this.kernel.call("kernel", { type: "update_agent", id: this.id, skin }).then((r) => (typeof r?.["error"] === "string" ? r["error"] : null));
  }

  /** Show the stock skin `name`. Null when shown; else why not (the skin shown stays). */
  pick(name) {
    const s = untracked(() => this.stock.value).find((x) => x.name === name);
    if (s === undefined) return `no stock skin ${name}`;
    const c = compileSkin(s.tokens);
    if (!c.ok) return `the skin ${name} does not compile: ${c.error}`;
    batch(() => {
      this.name.value = name;
      this.skin.value = c.skin;
    });
    return null;
  }
}
