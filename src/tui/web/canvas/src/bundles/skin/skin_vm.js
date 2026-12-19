import { ViewModel, batch, computed, signal } from "../../client/vm.js";
import { DEFAULT_SKINS, STOCK_SKINS } from "./stock.js";
import { compileSkin } from "./tokens.js";

// THE PAGE'S SKIN (#1100, MVVM): one view-model the entrypoint owns, read by every view that
// needs a resolved value (the terminals' theme and font, the GL clear colour) and drawn by
// `skin_view.js` as ONE <style id="fantastic-skin"> holding `:root { --fc-…: …; }`, which every
// view's CSS reads.
//
//   inputs     name, skin (the compiled skin shown); set only by `pick`
//   outputs    text (the token block), backdrop (web | native), colorScheme, values
//   commands   pick(name): the skin named, from the stock list, compiled; a name the list
//              does not hold, or a skin that does not compile, is refused (said, and the skin
//              shown stays)
//   services   stock (the skins by name), backdrop (this tab's: web or native)

/** The browser's own widgets (scrollbars, form controls) follow the skin: only `day` is light. */
export const colorSchemeOf = (name) => (name === "day" ? "light" : "dark");

export class SkinVM extends ViewModel {
  name = signal("");
  skin = signal(null);
  text = computed(() => this.skin.value?.text ?? "");
  backdrop = computed(() => this.skin.value?.backdrop ?? "web");
  values = computed(() => this.skin.value?.values ?? new Map());
  colorScheme = computed(() => colorSchemeOf(this.name.value));

  constructor({ stock = STOCK_SKINS, backdrop = "web" } = {}) {
    super();
    this.stock = stock;
    // the stock skin this tab's backdrop starts with: one the list must hold
    const first = this.pick(DEFAULT_SKINS[backdrop]);
    if (first !== null) throw new Error(`[skin] ${first}`);
  }

  /** Show the stock skin `name`. Null when shown; else why not (the skin shown stays). */
  pick(name) {
    const s = this.stock.find((x) => x.name === name);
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
