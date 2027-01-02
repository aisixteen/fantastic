// WHO A CELL IS, AT A GLANCE (#1366): the small picture in its head, the word under its name, and how it does.
// Pure: strings in, strings out. A chat's picture is its robot, in the colour its record names (`ui.robot`), which
// does what the chat does (`face_view.js` puts it there); any other agent has the line icon of its kind. What a view says of itself
// (`ctx.page.head({state, label})`) is the word under the name and the badge on the picture.

import { tok } from "../bundles/skin/css.js";

const ICON = {
  moon: "M16.5 12.2A7 7 0 0 1 7.8 3.5a7 7 0 1 0 8.7 8.7z",
  sun: "M10 6.8a3.2 3.2 0 1 0 0 6.4 3.2 3.2 0 0 0 0-6.4M10 2v1.8M10 16.2V18M2 10h1.8M16.2 10H18M4.3 4.3l1.3 1.3M14.4 14.4l1.3 1.3M4.3 15.7l1.3-1.3M14.4 5.6l1.3-1.3",
  term: "M3 4h14v12H3zM6 8l2.5 2L6 12M10.5 12.5H14",
  file: "M5 3h6l4 4v10H5zM11 3v4h4",
  tree: "M4 4h12v12H4zM8.5 4v12M11 8h3M11 11.5h3",
  page: "M10 3a7 7 0 1 0 0 14 7 7 0 0 0 0-14M3 10h14M10 3c2.4 2 2.4 12 0 14M10 3c-2.4 2-2.4 12 0 14",
  mcp: "M5.5 10a2 2 0 1 0-.01 0M14.5 5a2 2 0 1 0-.01 0M14.5 15a2 2 0 1 0-.01 0M7.3 9l5.4-3M7.3 11l5.4 3",
  group: "M3 7h14v9H3zM3 7V4h6v3",
  clock: "M10 3a7 7 0 1 0 0 14 7 7 0 0 0 0-14M10 6v4l3 2",
  store: "M4 5.5c0-3 12-3 12 0v9c0 3-12 3-12 0zM4 5.5c0 3 12 3 12 0M4 10c0 3 12 3 12 0",
  model: "M10 2.5v15M2.5 10h15M4.7 4.7l10.6 10.6M15.3 4.7 4.7 15.3",
  spark: "M9 3l1.6 4.4L15 9l-4.4 1.6L9 15l-1.6-4.4L3 9l4.4-1.6zM15.5 13v4M13.5 15h4",
  key: "M7.5 9a3.5 3.5 0 1 0 0 .01M10.5 10.5 17 4M14 7l2 2",
  mail: "M3 5h14v10H3zM3 6l7 5 7-5",
  box: "M10 3l6.5 3.5v7L10 17l-6.5-3.5v-7zM3.5 6.5 10 10l6.5-3.5M10 10v7",
  lock: "M5 9h10v7H5zM7 9V7a3 3 0 0 1 6 0v2",
  unlock: "M5 9h10v7H5zM7 9V7a3 3 0 0 1 5.8-1",
  reload: "M15.5 10a5.5 5.5 0 1 1-1.7-4M14 3v3.2h-3.2",
  min: "M5 14h10",
  max: "M11.5 4H16v4.5M8.5 16H4v-4.5M16 4l-5 5M4 16l5-5",
  list: "M3.5 5.5h13M3.5 10h13M3.5 14.5h8",
  side: "M3 4h14v12H3zM8 4v12",
  close: "M5.5 5.5l9 9M14.5 5.5l-9 9",
};

/** The line icon `name`, in the text's colour. */
export const icon = (name) => `<svg class="ic" viewBox="0 0 20 20" aria-hidden="true"><path d="${ICON[name]}"/></svg>`;

/** The same icon with nothing of the page's style in it, for a view in its own shadow root. */
export const iconSvg = (name) => icon(name).replace("<svg ", '<svg fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" ');

/** The kinds of agent a cell names in words: [icon, word], by handler. */
const KIND = {
  "ai_chat.tools": ["spark", "chat"],
  "exec_bridge.tools": ["term", "terminal"],
  "file_bridge.tools": ["file", "file"],
  "mcp_client.tools": ["mcp", "mcp connector"],
  "py_agent.tools": ["spark", "python agent"],
  "canvas.tools": ["page", "canvas"],
  "view_group.tools": ["group", "group"],
  "scheduler.tools": ["clock", "schedule"],
  "ram_store.tools": ["store", "memory"],
  "sqlite_store.tools": ["store", "memory"],
  "user_store.tools": ["store", "home"],
  "credential_store.tools": ["key", "keys"],
  "mail.tools": ["mail", "mail"],
};

/** The icon and the word of an agent of `handler`: a handler this does not know is its own name in words. */
export function kindOf(handler) {
  const known = KIND[handler];
  if (known !== undefined) return { icon: known[0], word: known[1] };
  if (handler.endsWith("_backend.tools")) return { icon: "model", word: "model" };
  return { icon: "box", word: handler.replace(/\.tools$/, "").replaceAll("_", " ") };
}

/** The states a badge is drawn for, and its sign. At work there is none: the border of the picture runs (`ringCss`). An
 *  agent that is done needs no sign: its picture is at rest. */
const BADGE = { asks: "?", failed: "×", working: "" };

/** Whether an agent is a chat by its handler alone; a bundle over the chat says so itself (`ctx.page.head({chat})`). */
const isChat = (handler) => handler === "ai_chat.tools";

/** The badge of `state`: its class and its sign, both empty when idle or unknown. */
export const badgeOf = (state) => (state in BADGE ? { cls: `bdg ${state}`, sign: BADGE[state] } : { cls: "", sign: "" });

/** The class of an agent's picture. In a chat's stands its robot (`face_view.js`); its icon shows in a browser that draws none. */
export const faceClass = (chat) => `face ${chat ? "bot" : "tool"}`;

const WORD = { asks: "Asks you", done: "Done", failed: "Failed", working: "Working" };

/** The picture other views stand by an agent's name (`ctx.page.face`): a chat's robot, by its colour, or the icon of a kind. */
export const faceOf = (handler, chat, robot) => (chat ? { robot } : iconSvg(kindOf(handler).icon));

/** Who answers a view's question for an agent's picture (`ctx.page.face`) on a page with no agents list: the cells there, and
 *  what their views said of them (`heads`). */
export const faceIn = (cells, heads) => (id) => {
  const c = cells().get(id);
  if (c === undefined) return null;
  const said = heads().get(id);
  return faceOf(c.handler_module, said?.chat === true || isChat(c.handler_module), said?.robot ?? "generic");
};

const upper = (t) => t.slice(0, 1).toUpperCase() + t.slice(1);

/** The line under a cell's name: what its view says of itself, else a chat is idle and any other agent its kind. */
export function sublineOf(handler, said) {
  if (said !== undefined && said.label !== "") return upper(said.label);
  if (said !== undefined && said.state in WORD) return WORD[said.state];
  return isChat(handler) ? "Idle" : kindOf(handler).word;
}

/** One round of the light in the border of an agent at work, in ms. */
const ROUND = 1600;

/** The delay that puts a border drawn at `now` (ms) where every other one is: one clock for the whole page, so one made
 *  again goes on, and the agent's pictures run as one. */
export const ringAt = (now) => `-${now % ROUND}ms`;

/** THE BORDER OF AN AGENT AT WORK: `at` (a selector inside the picture's box) is a thin line
 *  around the picture (`--corner`: the picture's own corners), and a light runs along it. Only that light turns, under a
 *  mask, so nothing is laid out again; who asked for less motion sees the line whole and still. */
export const ringCss = (at) => `
  ${at} { --off: 4px; position: absolute; inset: calc(-1 * var(--off)); display: block; box-sizing: border-box; width: auto; height: auto; padding: 2px; overflow: hidden; pointer-events: none;
    border-radius: calc(var(--corner, ${tok("radius.card")}) + var(--off)); background: color-mix(in srgb, ${tok("color.status.info")} 24%, transparent); box-shadow: none;
    mask: linear-gradient(currentColor 0 0) content-box exclude, linear-gradient(currentColor 0 0); }
  ${at}::before { content: ""; position: absolute; inset: -25%; background: conic-gradient(transparent 45%, ${tok("color.status.info")} 92%, ${tok("color.accent.base")} 98%, transparent);
    animation: ring-round ${ROUND}ms linear infinite; animation-delay: var(--sd, 0ms); }
  @keyframes ring-round { to { transform: rotate(1turn); } }
  @media (prefers-reduced-motion: reduce) { ${at} { background: ${tok("color.status.info")}; } ${at}::before { display: none; } }
`;

/** `html` drawn into `el`, again only when `key` changed: a face made again would start its badge again. */
export const put = (el, key, html) => {
  if (el.dataset.drawn === key) return;
  el.dataset.drawn = key;
  el.innerHTML = html;
};

/** The style of the pictures and badges: the page's, and a dock's shadow root's. `--fs` is the picture's size. */
export const FACE_CSS = `
  .face { position: relative; flex: none; display: grid; place-items: center; width: var(--fs, 34px); height: var(--fs, 34px); border-radius: ${tok("radius.card")};
    background: ${tok("color.surface.button")}; color: ${tok("color.text.muted")}; font-style: normal; }
  .ic { flex: none; width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
  .face > .ic { width: 56%; height: 56%; }
  .face.bot { background: ${tok("color.face.ink")}; }
  .face.bot > .robot { width: 100%; height: 100%; border-radius: ${tok("radius.card")}; }
  .face.bot > .robot.none, .face.bot > .ic { display: none; }
  .face.bot:has(> .none) > .ic { display: block; color: ${tok("color.face.c")}; }
  [data-drawn]:has(> .face) { position: relative; flex: none; display: grid; }
  [data-drawn] > i:not([class^="face"], .bdg) { display: none; }
  .bdg { position: absolute; right: -5px; bottom: -4px; box-sizing: border-box; width: 17px; height: 17px; display: grid; place-items: center; border-radius: 50%;
    font: 750 11px/1 ${tok("font.family.sans")}; font-style: normal; box-shadow: 0 0 0 2.5px ${tok("color.surface.cell-lit")}; }
  .bdg.asks { background: ${tok("color.status.warn")}; color: ${tok("color.status.warn-on")}; }
  .bdg.failed { background: ${tok("color.status.error")}; color: ${tok("color.accent.on")}; }
  ${ringCss(".bdg.working")}
`;
