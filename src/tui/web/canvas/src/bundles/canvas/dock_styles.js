// THE DOCK'S STYLE (#1099): every colour, radius and font through the skin's tokens. It is put in
// the shadow root a dock is drawn in (the page's CSS stops there).

import { tint, tok } from "../skin/css.js";

export const DOCK_CSS = `
  .dock { position: relative; display: flex; width: 100%; height: 100%; min-width: 0; min-height: 0; box-sizing: border-box;
    color: ${tint("color.ink", 85)}; font: 12px ${tok("font.family.mono")}; }
  .dock-split { display: flex; flex: 1 1 0; width: 100%; height: 100%; min-width: 0; min-height: 0; }
  .dock-split.row { flex-direction: row; }
  .dock-split.col { flex-direction: column; }
  .dock-part { position: relative; display: flex; flex: 1 1 0; min-width: 0; min-height: 0; }
  /* a column view on a narrow page: the columns keep their width and the row scrolls */
  .dock.cols > .dock-split.row > .dock-part { min-width: 320px; }
  .dock.cols { overflow-x: auto; }
  .dock-handle { flex: 0 0 6px; background: ${tint("color.ink", 12)}; touch-action: none; z-index: 3; }
  .dock-split.row > .dock-handle { cursor: col-resize; }
  .dock-split.col > .dock-handle { cursor: row-resize; }
  .dock-handle:hover, .dock-handle.on { background: ${tint("color.accent.base", 45)}; }
  .dock-tabs { display: flex; flex: 1 1 0; flex-direction: column; width: 100%; min-width: 0; min-height: 0; }
  .dock-strip { display: flex; flex: none; gap: 2px; overflow-x: auto; background: ${tok("color.surface.bezel")};
    border-bottom: 1px solid ${tint("color.ink", 14)}; }
  .dock-tab { flex: none; border: 0; background: transparent; color: ${tint("color.ink", 65)}; font: inherit; padding: 6px 12px;
    cursor: grab; touch-action: none; white-space: nowrap; max-width: 220px; overflow: hidden; text-overflow: ellipsis; }
  .dock-tab:hover { background: ${tint("color.accent.base", 16)}; }
  .dock-tab[aria-selected="true"] { color: ${tok("color.page.text")}; box-shadow: inset 0 -2px 0 ${tok("color.accent.base")}; }
  .dock-stack { position: relative; flex: 1 1 0; min-height: 0; }
  .dock-page { position: absolute; inset: 0; display: flex; visibility: hidden; }
  .dock-page.on { visibility: visible; }
  .dock-leaf { position: relative; display: flex; flex: 1 1 0; flex-direction: column; width: 100%; min-width: 0; min-height: 0; }
  .dock-leaf-head { flex: none; box-sizing: border-box; padding: 4px 8px; background: ${tok("color.surface.bezel")};
    border-bottom: 1px solid ${tint("color.ink", 14)}; color: ${tint("color.ink", 70)}; font-weight: 600; letter-spacing: 0.5px;
    text-transform: uppercase; cursor: grab; touch-action: none; user-select: none; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dock-leaf.in-tabs > .dock-leaf-head { display: none; }
  .dock-leaf-body { position: relative; flex: 1 1 0; min-height: 0; overflow: hidden; }
  .dock-empty { margin: auto; color: ${tint("color.ink", 45)}; }
`;

/** The grey preview of where a drop lands, a fixed box over the page. */
export const OVERLAY_CSS = `position: fixed; z-index: 2147483000; pointer-events: none; box-sizing: border-box;
  background: ${tint("color.ink", 22)}; border: 2px solid ${tint("color.ink", 45)}; border-radius: ${tok("radius.control")};`;
