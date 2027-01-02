import day from "./stock/day.js";
import night from "./stock/night.js";
import dark from "./stock/dark.js";
import glass from "./stock/glass.js";
import ember from "./stock/ember.js";

// THE STOCK SKINS (#845): the ONE copy of each stock skin's tokens (W3C design tokens), embedded in
// the page. Each `stock/<name>.js` is a module (`export default {…};`, the tokens written as
// JSON); the skin agent (`skin.tools`) reads the same files at build time and its reflect carries
// them. The page draws from its own copy only when its first read of the agent did not reach it
// (the socket dropped): the backdrop's stock skin, until the reconnect reads the agent again.

/** The stock skins, in the agent's order: {name, tokens}. */
export const STOCK_SKINS = [
  { name: "day", tokens: day },
  { name: "night", tokens: night },
  { name: "dark", tokens: dark },
  { name: "glass", tokens: glass },
  { name: "ember", tokens: ember },
];
