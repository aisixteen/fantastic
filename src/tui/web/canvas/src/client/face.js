// WHO A CELL IS, AT A GLANCE (#1366): the small picture in its head, the word under its name, and how it does.
// Pure: strings in, strings out. A chat has a face, its shape and colour fixed by its id, so the same agent looks
// the same everywhere; any other agent has the line icon of its kind. What a view says of itself
// (`ctx.page.head({state, label})`) is the word under the name and the badge on the picture.

import { tok } from "../bundles/skin/css.js";

const ICON = {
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

/** Eyes and mouth of each of the five faces. */
const FACES = [
  [7, 13, "M8 13.2q2 1.6 4 0"],
  [6.5, 12.5, "M8 13.4h4"],
  [7.5, 13.5, "M8.4 13q1.6 1.4 3.2 0"],
  [7, 13, "M8.6 13.3q1.4 1.8 2.8 0"],
  [6, 14, "M7.5 13q2.5 2 5 0"],
];

/** Which of the five faces agent `id` has: always the same one. */
export function toneOf(id) {
  let h = 0;
  for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) >>> 0;
  return h % FACES.length;
}

/** The states a badge is drawn for, and its sign (working: a turning ring). */
const BADGE = { asks: "?", done: "✓", failed: "×", working: "" };

/** Whether an agent is a chat by its handler alone; a bundle over the chat says so itself (`ctx.page.head({chat})`). */
const isChat = (handler) => handler === "ai_chat.tools";

/** The picture of agent `id` of `handler`, with the badge of `state` (none when idle or unknown). */
export function faceHtml(id, handler, state = "", chat = isChat(handler)) {
  const badge = state in BADGE ? `<i class="bdg ${state}">${BADGE[state]}</i>` : "";
  if (!chat) return `<i class="face tool">${icon(kindOf(handler).icon)}${badge}</i>`;
  const n = toneOf(id);
  const [l, r, mouth] = FACES[n];
  return `<i class="face t${n}"><svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="${l}" cy="9" r="1.35"/><circle cx="${r}" cy="9" r="1.35"/><path d="${mouth}"/></svg>${badge}</i>`;
}

const WORD = { asks: "Asks you", done: "Done", failed: "Failed", working: "Working" };

/** The same picture as one drawing with nothing of the page's style in it, for a view in its own shadow root. */
export function faceSvg(id, handler, chat = isChat(handler)) {
  if (!chat) return iconSvg(kindOf(handler).icon);
  const n = toneOf(id);
  const [l, r, mouth] = FACES[n];
  const ink = tok("color.face.ink");
  return `<svg viewBox="0 0 20 20" aria-hidden="true"><rect width="20" height="20" rx="7" style="fill:${tok(`color.face.${"abcde"[n]}`)}"/><g style="fill:${ink}"><circle cx="${l}" cy="9" r="1.35"/><circle cx="${r}" cy="9" r="1.35"/></g><path d="${mouth}" style="fill:none;stroke:${ink};stroke-width:1.4;stroke-linecap:round"/></svg>`;
}

/** Who answers a view's question for an agent's picture (`ctx.page.face`) on a page with no agents list: the cells there. */
export const faceIn = (cells) => (id) => {
  const c = cells().get(id);
  return c === undefined ? null : faceSvg(id, c.handler_module);
};

const upper = (t) => t.slice(0, 1).toUpperCase() + t.slice(1);

/** The line under a cell's name: what its view says of itself, else a chat is idle and any other agent its kind. */
export function sublineOf(handler, said) {
  if (said !== undefined && said.label !== "") return upper(said.label);
  if (said !== undefined && said.state in WORD) return WORD[said.state];
  return isChat(handler) ? "Idle" : kindOf(handler).word;
}

/** One turn of the ring of an agent at work. */
const TURN = "900ms";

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
  .face > svg:not(.ic) { width: 100%; height: 100%; fill: currentColor; }
  .face > svg:not(.ic) path { fill: none; stroke: currentColor; stroke-width: 1.4; stroke-linecap: round; stroke-linejoin: round; }
  .ic { flex: none; width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
  .face > .ic { width: 56%; height: 56%; }
  ${[0, 1, 2, 3, 4].map((n) => `.face.t${n} { background: ${tok(`color.face.${"abcde"[n]}`)}; color: ${tok("color.face.ink")}; }`).join("\n  ")}
  .bdg { position: absolute; right: -5px; bottom: -4px; box-sizing: border-box; width: 17px; height: 17px; display: grid; place-items: center; border-radius: 50%;
    font: 750 11px/1 ${tok("font.family.sans")}; font-style: normal; box-shadow: 0 0 0 2.5px ${tok("color.surface.cell-lit")}; }
  .bdg.asks { background: ${tok("color.status.warn")}; color: ${tok("color.status.warn-on")}; }
  .bdg.done { background: ${tok("color.status.ok")}; color: ${tok("color.status.ok-on")}; }
  .bdg.failed { background: ${tok("color.status.error")}; color: ${tok("color.accent.on")}; }
  .bdg.working { background: ${tok("color.surface.cell-lit")}; }
  .bdg.working::before { content: ""; box-sizing: border-box; width: 13px; height: 13px; border-radius: 50%; border: 2px solid ${tok("color.status.info")}; border-top-color: transparent;
    animation: face-turn ${TURN} linear infinite; }
  @keyframes face-turn { to { transform: rotate(1turn); } }
`;
