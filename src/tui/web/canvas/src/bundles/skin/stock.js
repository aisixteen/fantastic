import day from "./stock/day.tokens.json" with { type: "json" };
import dark from "./stock/dark.tokens.json" with { type: "json" };
import glass from "./stock/glass.tokens.json" with { type: "json" };

// THE STOCK SKINS — read-only, built in; the skin view-model (`skin_vm.js`) picks from them.
//
//   day    web     black and white glass over a light dotted page
//   dark   web     the default: the canvas's own look, deep blue-black and a lilac accent
//   glass  native  translucent, for a window over a native vibrancy backdrop

export const STOCK_SKINS = [
  { name: "day", note: "black and white glass over a light page; colour only for state", tokens: day},
  { name: "dark", note: "the canvas's own look: deep blue-black, a lilac accent (the web default)", tokens: dark},
  { name: "glass", note: "translucent, over the window's native material (the app, macOS and Windows)", tokens: glass},
];

/** The stock skin each backdrop starts with. */
export const DEFAULT_SKINS = { web: "dark", native: "glass" };

export const stockSkin = (name) => STOCK_SKINS.find((s) => s.name === name);
