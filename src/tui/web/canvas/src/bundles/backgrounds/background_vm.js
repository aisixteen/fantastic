import { ViewModel, computed, signal } from "../../client/vm.js";
import { DEFAULT_BG_SOURCE } from "./default_bg.js";

// THE PAGE'S BACKGROUND (#1100, MVVM): one view-model the entrypoint owns, drawn by
// `background_view.js` as a part of the ONE shared GL scene (`canvas:bg`).
//
//   inputs     source (the canvas's `bg.source`: null is the stock one, "" is none),
//              web (the skin's backdrop is the page's own: a native one shows the window's
//              material, and no background is drawn)
//   outputs    shown: {background: drawn | none, source}
//   commands   show(source), backdrop(web)

/** The background a canvas state draws: its `bg.source`, the stock one when none is set, nothing for "". */
export const bgSourceOf = (bg) => (bg.source === null ? DEFAULT_BG_SOURCE : bg.source);

/** What the background canvas draws: `drawn` (and its source) under a web backdrop, `none` (no source) under a native one. */
export const bgOf = (web, bg) => (web ? { background: "drawn", source: bgSourceOf(bg) } : { background: "none", source: "" });

export class BackgroundVM extends ViewModel {
  source = signal(null);
  web = signal(true);
  shown = computed(() => bgOf(this.web.value, { source: this.source.value }));

  /** The canvas's background: its `bg.source` (null: the stock one; "": none). */
  show(source) {
    this.source.value = source;
  }

  /** The skin's backdrop: true when the page paints its own. */
  backdrop(web) {
    this.web.value = web;
  }
}
