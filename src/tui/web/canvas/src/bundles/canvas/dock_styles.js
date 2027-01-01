// THE DOCK'S STYLE (#1099): every colour, radius and font through the skin's tokens. It is put in
// the shadow root a dock is drawn in (the page's CSS stops there).

import { tint, tok } from "../skin/css.js";
import { FACE_CSS } from "../../client/face.js";

export const DOCK_CSS = `
  ${FACE_CSS}
  .dock { position: relative; display: flex; width: 100%; height: 100%; min-width: 0; min-height: 0; box-sizing: border-box;
    color: ${tok("color.text.primary")}; font: 13px ${tok("font.family.sans")}; }
  .dock-split { display: flex; flex: 1 1 0; width: 100%; height: 100%; min-width: 0; min-height: 0; }
  .dock-split.row { flex-direction: row; }
  .dock-split.col { flex-direction: column; }
  .dock-part { position: relative; display: flex; flex: 1 1 0; min-width: 0; min-height: 0; }
  .dock-handle { position: relative; flex: 0 0 7px; touch-action: none; z-index: 3; }
  .dock-handle::after { content: ""; position: absolute; inset: 0 3px; background: ${tint("color.ink", 12)}; }
  .dock-split.col > .dock-handle::after { inset: 3px 0; }
  .dock-split.row > .dock-handle { cursor: col-resize; }
  .dock-split.col > .dock-handle { cursor: row-resize; }
  .dock-handle:hover::after, .dock-handle.on::after { background: ${tok("color.accent.base")}; }
  .dock-tabs { display: flex; flex: 1 1 0; flex-direction: column; width: 100%; min-width: 0; min-height: 0; }
  .dock-strip { display: flex; flex: none; gap: 2px; padding: 0 12px; overflow-x: auto; scrollbar-width: none; }
  .dock-tab { flex: none; border: 0; background: transparent; color: ${tok("color.text.muted")}; font: inherit; padding: 9px 14px; border-radius: ${tok("radius.card")} ${tok("radius.card")} 0 0;
    cursor: grab; touch-action: none; white-space: nowrap; max-width: 220px; overflow: hidden; text-overflow: ellipsis; }
  .dock-tab:hover { color: ${tok("color.text.bright")}; }
  .dock-tab:focus-visible, .dock-add:focus-visible { outline: 2px solid ${tok("color.accent.base")}; outline-offset: -2px; }
  .dock-tab[aria-selected="true"] { color: ${tok("color.text.bright")}; background: ${tint("color.ink", 10)}; font-weight: 600; }
  .dock-stack { position: relative; flex: 1 1 0; min-height: 0; background: ${tint("color.ink", 4)}; }
  .dock-page { position: absolute; inset: 0; display: flex; visibility: hidden; }
  .dock-page.on { visibility: visible; }
  .dock-leaf { position: relative; display: flex; flex: 1 1 0; flex-direction: column; width: 100%; min-width: 0; min-height: 0; }
  .dock-leaf-head { flex: none; box-sizing: border-box; display: flex; align-items: center; gap: 9px; padding: 6px 14px; --fs: 24px;
    cursor: grab; touch-action: none; user-select: none; -webkit-user-select: none; white-space: nowrap; }
  .dock-leaf-head b, .dock-leaf-head small { overflow: hidden; text-overflow: ellipsis; }
  .dock-leaf-head b { flex: 0 1 auto; font-weight: 650; color: ${tok("color.text.bright")}; }
  .dock-leaf-head small { flex: 1 1 0; min-width: 0; font-size: 12.5px; color: ${tok("color.text.muted")}; }
  .dock-leaf-head small.asks { color: ${tok("color.status.warn-text")}; }
  .dock-leaf-head small.working { color: ${tok("color.status.info")}; }
  .dock-leaf-head small.failed { color: ${tok("color.status.error-text")}; }
  .dock-leaf.in-tabs > .dock-leaf-head { display: none; }
  .dock-leaf-body { position: relative; flex: 1 1 0; min-height: 0; overflow: hidden; }
  .dock-empty { margin: auto; color: ${tok("color.text.muted")}; }
  .dock-add { display: none; }

  /* THE COLUMN VIEW (#1366): each cell as the free canvas draws it, one under another, most of the page high, and the view
     scrolls down through them; a handle between two makes the one higher, the other lower */
  .dock.cols { padding: 8px 14px 14px; overflow-y: auto; }
  .dock.cols > .dock-split.col { flex: none; height: calc(var(--parts) * 78dvh); }
  .dock.cols > .dock-split.col > .dock-part { min-height: 200px; scroll-margin-top: 8px; }
  .dock.cols > .dock-split.col > .dock-handle { flex-basis: 12px; }
  .dock.cols > .dock-split.col > .dock-handle::after { inset: 4px calc(50% - 22px); border-radius: ${tok("radius.tag")}; opacity: 0; }
  .dock.cols > .dock-split.col > .dock-handle:hover::after, .dock.cols > .dock-split.col > .dock-handle.on::after { opacity: 1; }
  .dock.cols > .dock-leaf, .dock.cols > .dock-split > .dock-part > * { overflow: hidden; border-radius: ${tok("radius.bezel")};
    background: linear-gradient(158deg, ${tok("color.surface.cell-lit")} 0, ${tok("color.surface.cell")} 100%);
    box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}, ${tok("shadow.bezel")}; }
  .dock.cols .dock-leaf.see-through { background: none; }
  .dock.cols > .dock-leaf > .dock-leaf-head, .dock.cols > .dock-split > .dock-part > .dock-leaf > .dock-leaf-head { height: 54px; display: grid; grid-template-columns: auto 1fr;
    gap: 0 11px; align-content: center; align-items: center; line-height: 1.28; --fs: 34px; }
  .dock.cols > .dock-leaf > .dock-leaf-head > .dock-face, .dock.cols > .dock-split > .dock-part > .dock-leaf > .dock-leaf-head > .dock-face { grid-row: 1 / 3; }
  .dock.cols > .dock-leaf > .dock-leaf-head > b, .dock.cols > .dock-split > .dock-part > .dock-leaf > .dock-leaf-head > b { font-size: 14px; align-self: end; }
  .dock.cols > .dock-leaf > .dock-leaf-head > small, .dock.cols > .dock-split > .dock-part > .dock-leaf > .dock-leaf-head > small { align-self: start; }

  /* A PHONE: each of them one height, side by side is no room for, and the page scrolls through them (#1366) */
  @media (max-width: 767px) {
    .dock.cols { height: auto; padding: 8px 8px 0; overflow: visible; }
    .dock.cols > .dock-split { display: block; height: auto; }
    .dock.cols > .dock-split > .dock-handle { display: none; }
    .dock.cols .dock-split.row { flex-direction: column; }
    .dock.cols > .dock-leaf, .dock.cols > .dock-split > .dock-part { height: 78dvh; min-width: 0; margin-bottom: 12px; scroll-margin-top: 8px; }
    .dock-leaf-head { touch-action: auto; }
    .dock-add { display: block; width: 100%; height: 150px; border: 0; background: none; color: ${tok("color.text.muted")}; font: 15px ${tok("font.family.sans")};
      touch-action: manipulation; user-select: none; -webkit-user-select: none; cursor: pointer; }
  }
  @media (prefers-reduced-motion: reduce) { *, *::before, *::after { animation: none !important; transition: none !important; } }
`;

/** The grey preview of where a drop lands, a fixed box over the page. */
export const OVERLAY_CSS = `position: fixed; z-index: 2147483000; pointer-events: none; box-sizing: border-box;
  background: ${tint("color.ink", 22)}; border: 2px solid ${tint("color.ink", 45)}; border-radius: ${tok("radius.control")};`;
