// Canvas compositor styles — ported from canvas_webapp/index.html's <style>
// block; the look is #1366's. Injected by mountCanvas().

import { tint, tok } from "../skin/css.js";
import { FACE_CSS } from "../../client/face.js";

/** How long what comes onto the page takes: a cell, and the small things over it (the popup, a menu, a toast). */
const CELL_IN = "240ms";
export const OVER_IN = "160ms";

/** The glow's way to the cell chosen next, and how it comes. */
const GLOW_WAY = "900ms cubic-bezier(0.2, 0.8, 0.2, 1)";
const GLOW_IN = "700ms ease";

/** What the view switch and the day and night switch take of the pane's upper right corner. */
const SWITCH = "322px";

/** A text's end fades out where the head's controls lie over it. */
const UNDER_CONTROLS = `-webkit-mask-image: linear-gradient(90deg, ${tok("color.ink")} calc(100% - 184px), transparent calc(100% - 156px)); mask-image: linear-gradient(90deg, ${tok("color.ink")} calc(100% - 184px), transparent calc(100% - 156px));`;

export const CANVAS_CSS = `
  ${FACE_CSS}
  html, body { margin: 0; padding: 0; height: 100%; background: ${tok("color.page.bg")}; color: ${tok("color.page.text")}; font-family: ${tok("font.family.sans")}; overflow: hidden; }
  #bg, .bg-flow { position: fixed; inset: 0; width: 100vw; height: 100vh; z-index: 0; pointer-events: none; display: block; }
  #page { position: relative; display: flex; flex-direction: row; width: 100%; height: 100vh; z-index: 1; }
  #side { flex: 0 0 auto; height: 100vh; overflow: hidden; }
  #side[hidden], #scrim[hidden] { display: none; }
  #canvas { position: relative; flex: 1 1 0; min-width: 0; height: 100vh; overflow: hidden; z-index: 1; }
  /* THE LISTS AND THE PANE beside them (#1366): the lists stand on the page's own light, the canvas is one pane; the
     list draws the row of what the pane shows in the pane's colour, so the two are one piece */
  @media (min-width: 768px) {
    #page.lists > #canvas { height: calc(100vh - 28px); margin: 14px 14px 14px 0; border-radius: ${tok("radius.bezel")}; background: ${tok("color.surface.sheet")}; }
  }
  /* under 768px (#1288) the sidebar, when opened, is drawn OVER the column: the canvas stays edge to edge */
  #side.over { position: absolute; left: 0; top: 0; bottom: 0; height: auto; box-sizing: border-box; width: min(86vw, 340px); z-index: 80; border-radius: 0 ${tok("radius.bezel")} ${tok("radius.bezel")} 0;
    background: linear-gradient(158deg, ${tok("color.surface.cell-lit")} 0, ${tok("color.surface.cell")} 100%); box-shadow: ${tok("shadow.bezel-lifted")};
    animation: side-in ${CELL_IN} ${tok("easing.standard")}; }
  @keyframes side-in { from { transform: translateX(-100%); } }
  #scrim { position: absolute; inset: 0; z-index: 79; background: ${tint("color.shade", 55)}; animation: cell-in ${CELL_IN} ${tok("easing.standard")}; }
  .canvas-world { position: absolute; inset: 0; transform-origin: 0 0; }
  /* its own layer only while it pans / zooms (canvas.js moving) */
  #canvas.moving .canvas-world { will-change: transform; }
  #canvas.panning { cursor: grabbing; }
  /* a tree drag over the canvas: the drop highlight (#134, #135) */
  #canvas.drop-target { box-shadow: inset 0 0 0 2px ${tint("color.accent.base", 55)}; }

  /* THE DOTS of the free canvas and THE GLOW behind the chosen cell (#1366): still layers, moved by transform alone.
     Neither is drawn again while the page rests */
  .canvas-grid, .canvas-glow { position: absolute; display: none; pointer-events: none; transform-origin: 0 0; }
  #canvas[data-view="spatial"] > .canvas-grid { display: block; left: 0; top: 0; width: calc(143% + 120px); height: calc(143% + 120px);
    background: radial-gradient(circle, ${tint("color.accent.text", 22)} 1.2px, transparent 1.7px) 0 0 / 40px 40px; }
  #canvas.lit[data-view="spatial"] > .canvas-glow { display: block; }
  .canvas-glow { left: -560px; top: -560px; width: 1120px; height: 1120px; opacity: 0; --glow: ${tint("color.accent.deep", 50)};
    background: radial-gradient(closest-side, var(--glow) 0, transparent 100%); transition: transform ${GLOW_WAY}, opacity ${GLOW_IN}; }
  .canvas-glow.on { opacity: 1; }
  .canvas-glow[data-state="asks"] { --glow: ${tint("color.status.warn", 36)}; }
  .canvas-glow[data-state="failed"] { --glow: ${tint("color.status.error", 36)}; }

  /* A CELL (#1366): one plate with one slim head in it, then the agent's own view. Its controls lie over the head's end
     and its corners' handles over its border, both only while the pointer or the keyboard is on the cell, or it is the
     chosen one; nothing in the cell moves for them. A touch screen has no hover: there they show on the chosen one. */
  .agent-frame {
    position: absolute;
    display: flex;
    flex-direction: column;
    z-index: 2;
    border-radius: ${tok("radius.bezel")};
    /* a cell's layout stays inside it (no paint containment: the handles and the shadow are outside) */
    contain: layout style;
  }
  .agent-frame::before {
    content: ""; position: absolute; inset: 0; z-index: -1; border-radius: ${tok("radius.bezel")};
    /* a painted gradient, NO backdrop blur (E70): a blur is filtered again on every frame of what is behind it */
    background: linear-gradient(158deg, ${tok("color.surface.cell-lit")} 0, ${tok("color.surface.cell")} 100%);
    /* NO TRANSITIONS on the shadow (E73): a fade paints it again on every frame */
    box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}, ${tok("shadow.bezel")};
  }
  .agent-frame.dragging::before, .agent-frame.resizing::before { box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}, ${tok("shadow.bezel-lifted")}; }
  /* the cell's border is caught a little outside it: the pointer beside the cell shows its controls too */
  .frame-reach { position: absolute; inset: -12px; z-index: -2; }
  .agent-frame.minimized > .frame-reach { bottom: auto; height: 78px; pointer-events: auto; }
  /* a view drawn in the shared GL scene is behind the page: its cell has no plate over it */
  .agent-frame.see-through::before { background: none; }
  /* the ring: the chosen cell's, faint on the one under the pointer */
  .agent-frame::after { content: ""; position: absolute; inset: 0; z-index: 4; border-radius: ${tok("radius.bezel")}; pointer-events: none; opacity: 0;
    box-shadow: 0 0 0 2px ${tok("color.accent.base")}; }
  .agent-frame:hover::after { opacity: 0.45; }
  .agent-frame.chosen::after { opacity: 1; }
  .agent-frame.chosen { z-index: 3; }
  .agent-frame.dragging { z-index: 9; }
  .frame-head {
    position: relative; z-index: 3; flex: none; box-sizing: border-box; height: 54px; padding: 8px 12px 8px 14px;
    display: flex; align-items: center; gap: 11px; cursor: grab; user-select: none; -webkit-user-select: none;
    color: ${tok("color.text.bright")}; font: 14px/1.28 ${tok("font.family.sans")};
  }
  .agent-frame.dragging .frame-head { cursor: grabbing; }
  .frame-head .who { flex: 1 1 0; min-width: 0; }
  .frame-head .who b, .frame-head .who small { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .frame-head .who b { font-weight: 680; }
  .frame-head .who small { font-size: 12.5px; color: ${tok("color.text.muted")}; }
  .frame-head .who small.asks, .far-card small.asks { color: ${tok("color.status.warn-text")}; }
  .frame-head .who small.working, .far-card small.working { color: ${tok("color.status.info")}; }
  .frame-head .who small.failed, .far-card small.failed { color: ${tok("color.status.error-text")}; }
  /* the lock of a locked cell shows at rest too, where the controls come */
  .frame-head .locked-mark { display: none; color: ${tok("color.status.warn-text")}; }
  .agent-frame.locked > .frame-head .locked-mark { display: grid; }
  .frame-head .actions { position: absolute; right: 0; top: 1px; bottom: 1px; padding: 0 8px 0 34px; display: flex; gap: 1px; align-items: center; opacity: 0; }
  .agent-frame.chosen > .frame-head .actions, .agent-frame:focus-within > .frame-head .actions { opacity: 1; }
  @media (hover: hover) { .agent-frame:hover > .frame-head .actions { opacity: 1; } }
  /* what is under them gives way to them: a plate behind them would show on a skin whose cells are glass */
  .agent-frame.chosen > .frame-head .who, .agent-frame:focus-within > .frame-head .who { ${UNDER_CONTROLS} }
  .agent-frame.chosen > .frame-head .locked-mark, .agent-frame:focus-within > .frame-head .locked-mark { visibility: hidden; }
  @media (hover: hover) { .agent-frame:hover > .frame-head .who { ${UNDER_CONTROLS} } .agent-frame:hover > .frame-head .locked-mark { visibility: hidden; } }
  /* unseen, the controls take no press: a press there is on the head (it drags, or on a touch screen chooses the cell) */
  .agent-frame:not(:hover):not(.chosen):not(:focus-within) > .frame-head .actions { pointer-events: none; }
  @media (hover: none) { .agent-frame:not(.chosen):not(:focus-within) > .frame-head .actions { pointer-events: none; } }
  .frame-head .actions button { display: grid; place-items: center; width: 30px; height: 30px; padding: 0; border: 0; border-radius: ${tok("radius.control")};
    background: transparent; color: ${tok("color.text.muted")}; cursor: pointer; }
  .frame-head .actions button:hover { background: ${tint("color.ink", 12)}; color: ${tok("color.text.bright")}; }
  .frame-head .actions button:focus-visible { outline: 2px solid ${tok("color.accent.base")}; outline-offset: -2px; }
  .frame-head .actions button[aria-pressed="true"] { color: ${tok("color.accent.text")}; }
  .frame-head .actions .lock.locked { color: ${tok("color.status.warn-text")}; }
  /* MINIMIZED (owner 2026-10-12): the head alone; the body stays mounted at its size (a terminal keeps its rows), only hidden */
  .agent-frame.minimized > .frame-body, .agent-frame.minimized > .resize-handle { visibility: hidden; pointer-events: none; }
  .agent-frame.minimized { pointer-events: none; }
  .agent-frame.minimized > .frame-head, .agent-frame.minimized > .far-card { pointer-events: auto; }
  .agent-frame.minimized::before, .agent-frame.minimized::after, .agent-frame.minimized > .far-card { bottom: auto; height: 54px; }
  .frame-body { position: relative; z-index: 2; flex: 1 1 0; min-height: 0; overflow: hidden; background: transparent; border-radius: 0 0 ${tok("radius.bezel")} ${tok("radius.bezel")}; }
  /* A HANDLE ON EACH CORNER: an arc that follows the cell's own corner */
  .resize-handle { position: absolute; width: 26px; height: 26px; z-index: 5; opacity: 0; touch-action: none; }
  .agent-frame:hover > .resize-handle, .agent-frame.chosen > .resize-handle, .agent-frame.resizing > .resize-handle { opacity: 1; }
  .resize-handle::after { content: ""; position: absolute; box-sizing: border-box; width: 20px; height: 20px; border: 0 solid ${tok("color.accent.base")}; }
  .resize-handle.nw { left: -8px; top: -8px; cursor: nwse-resize; }
  .resize-handle.nw::after { left: 2px; top: 2px; border-width: 4px 0 0 4px; border-top-left-radius: ${tok("radius.handle")}; }
  .resize-handle.ne { right: -8px; top: -8px; cursor: nesw-resize; }
  .resize-handle.ne::after { right: 2px; top: 2px; border-width: 4px 4px 0 0; border-top-right-radius: ${tok("radius.handle")}; }
  .resize-handle.se { right: -8px; bottom: -8px; cursor: nwse-resize; }
  .resize-handle.se::after { right: 2px; bottom: 2px; border-width: 0 4px 4px 0; border-bottom-right-radius: ${tok("radius.handle")}; }
  .resize-handle.sw { left: -8px; bottom: -8px; cursor: nesw-resize; }
  .resize-handle.sw::after { left: 2px; bottom: 2px; border-width: 0 0 4px 4px; border-bottom-left-radius: ${tok("radius.handle")}; }

  /* FAR AWAY (#1366) a cell's text cannot be read: each cell is a card that says who it is and how it does. Its view stays
     mounted and is not drawn. \`--iz\` is 1 / the zoom, so the card's own text keeps its size on the screen */
  .far-card { position: absolute; inset: 0; z-index: 3; display: none; place-content: center; justify-items: center; gap: 0.35em; padding: 4%; box-sizing: border-box;
    text-align: center; cursor: grab; user-select: none; -webkit-user-select: none; color: ${tok("color.text.bright")};
    font: calc(15px * var(--iz, 2)) / 1.25 ${tok("font.family.sans")}; --fs: 2.7em; }
  .far-card .face, .far-card .robot { border-radius: ${tok("radius.bezel")}; }
  .far-card b, .far-card small { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .far-card b { font-weight: 680; }
  .far-card small { font-size: 0.8em; color: ${tok("color.text.muted")}; }
  .far-card .bdg:not(.working) { width: 1.45em; height: 1.45em; font-size: 0.8em; }
  .far-card .bdg.working { --off: 0.24em; --corner: ${tok("radius.bezel")}; padding: 0.11em; }
  #canvas.far .far-card { display: grid; }
  #canvas.far .agent-frame > .frame-head, #canvas.far .agent-frame > .frame-body { visibility: hidden; }
  #canvas.far .agent-frame > .resize-handle { display: none; }
  #canvas.far .agent-frame.chosen::after { box-shadow: 0 0 0 calc(2px * var(--iz, 2)) ${tok("color.accent.base")}; }
  #canvas.far .agent-frame.minimized > .far-card { grid-auto-flow: column; align-items: center; font-size: 15px; --fs: 32px; }
  #canvas.far .agent-frame.minimized > .far-card small { display: none; }

  /* A PHONE's columns stand one under another (dock_styles.js): their host scrolls */
  @media (max-width: 767px) { #canvas > [data-part="col-dock"] { overflow-y: auto !important; overscroll-behavior: contain; } #canvas { touch-action: manipulation; } }

  /* AN EMPTY CANVAS says how to begin */
  .canvas-empty { position: absolute; inset: 0; z-index: 1; display: grid; place-content: center; justify-items: center; gap: 4px; text-align: center; pointer-events: none;
    color: ${tok("color.text.muted")}; font: 15px/1.5 ${tok("font.family.sans")}; }
  .canvas-empty[hidden] { display: none; }
  .canvas-empty b { font-size: 1.3em; color: ${tok("color.text.bright")}; }
  .canvas-empty kbd { padding: 2px 7px; border-radius: ${tok("radius.key")}; background: ${tint("color.ink", 10)}; color: ${tok("color.text.bright")}; font: inherit; }
  /* A CELL THAT CAME fades in, by opacity alone: its box is read while it plays (the zoom of a preview, the
     drops), and the fade is the compositor's, no shadow is painted again. canvas.js takes the class off after it */
  .agent-frame.came { animation: cell-in ${CELL_IN} ${tok("easing.standard")}; }
  @keyframes cell-in { from { opacity: 0; } }
  .agent-frame.flash::after { opacity: 1; box-shadow: ${tok("shadow.flash")}; }
  .canvas-toast { position: fixed; bottom: 18px; left: 50%; transform: translateX(-50%); z-index: 1100;
    background: ${tok("color.surface.toast")}; color: ${tok("color.status.error-text")}; padding: 8px 14px; border-radius: ${tok("radius.panel")};
    font: 13px ${tok("font.family.mono")}; box-shadow: ${tok("shadow.toast")};
    animation: toast-in ${OVER_IN} ${tok("easing.standard")}; }
  @keyframes toast-in { from { opacity: 0; transform: translate(-50%, 8px); } }
  /* VIEWING ONE AGENT FULL: no world transform, the frame fills the page */
  #canvas.full-view .canvas-world { transform: none !important; }
  #canvas.full-view .agent-frame.full { left: 14px !important; top: 52px !important;
    width: calc(100% - 28px) !important; height: calc(100% - 66px) !important; }
  #canvas.full-view .agent-frame.full .resize-handle, #canvas.full-view .agent-frame.full > .frame-reach { display: none; }
  /* FIT (#905): the selected agent fills the pane (the frame is sized by the page): one head, no controls, no camera. The
     view switch lies over the end of the last head */
  #canvas.fit .canvas-world { transform: none !important; }
  #canvas.fit .agent-frame::before, #canvas.fit .agent-frame::after,
  #canvas.fit .agent-frame > .frame-head > .actions, #canvas.fit .agent-frame > .frame-reach,
  #canvas.fit .agent-frame > .resize-handle, #canvas.fit .agent-frame > .far-card { display: none; }
  #canvas.fit .agent-frame > .frame-body { border-radius: 0; }
  #canvas.fit .agent-frame > .frame-head { box-sizing: border-box; height: 72px; cursor: default; padding: 10px 24px 0; --fs: 44px; }
  #canvas.fit .agent-frame > .frame-head .who { -webkit-mask-image: none; mask-image: none; }
  #canvas.fit .agent-frame > .frame-head .who b { font-size: 18px; }
  #canvas.fit .agent-frame.chat > .frame-head { padding-left: max(24px, calc((100% - 780px) / 2)); }
  @media (min-width: 768px) { .lists #canvas.fit .agent-frame:last-child > .frame-head { padding-right: ${SWITCH}; } }
  @media (max-width: 767px) { .lists #canvas.fit .agent-frame > .frame-head { height: 58px; padding: 6px 60px 0 66px; --fs: 34px; } #canvas.fit .agent-frame > .frame-head .who b { font-size: 16px; } }
  /* a file opened from a chat stands beside it (#1374): a line between the two */
  #canvas.fit .agent-frame.beside > .frame-body { box-shadow: inset 1px 0 0 ${tok("color.line.button")}; }
  /* a file opened in the chat's place is drawn over it: what is under it stays mounted, unseen (its place and draft keep) */
  #canvas.file-over .agent-frame.covered, #canvas.file-over > [data-part="col-dock"] { visibility: hidden; }
  /* THE VIEW SWITCH: One | Columns | Free, a pill over the pane's corner; what marks the shown one slides to it */
  .view-switch { position: absolute; right: 14px; top: 12px; z-index: 70; box-sizing: border-box; display: grid; grid-template-columns: repeat(3, 82px); padding: 3px;
    border-radius: ${tok("radius.card")}; background: ${tok("color.surface.cell")}; box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}, ${tok("shadow.bezel")}; }
  .view-switch[hidden] { display: none; }
  .view-switch::before { content: ""; position: absolute; left: 3px; top: 3px; bottom: 3px; width: 82px; border-radius: ${tok("radius.control")};
    background: ${tint("color.ink", 14)}; box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}; transition: transform ${CELL_IN} ${tok("easing.standard")}; }
  #canvas[data-view="col"] > .view-switch::before { transform: translateX(82px); }
  #canvas[data-view="spatial"] > .view-switch::before { transform: translateX(164px); }
  .view-switch button { position: relative; height: 30px; padding: 0; border: 0; border-radius: ${tok("radius.control")}; background: none; color: ${tok("color.text.muted")};
    font: 14px ${tok("font.family.sans")}; text-align: center; cursor: pointer; }
  .view-switch button:hover, .view-switch button[aria-pressed="true"] { color: ${tok("color.text.primary")}; }
  .view-switch button[aria-pressed="true"] { font-weight: 600; }
  .view-switch button:focus-visible, .side-open:focus-visible, .theme-switch:focus-visible { outline: 2px solid ${tok("color.accent.base")}; outline-offset: -2px; }
  /* DAY AND NIGHT: a button beside the view switch; where there is no view switch, in its corner */
  .theme-switch { position: absolute; right: 274px; top: 12px; z-index: 70; display: grid; place-items: center; width: 36px; height: 36px; padding: 0; border: 0;
    border-radius: ${tok("radius.card")}; background: ${tok("color.surface.cell")}; box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}, ${tok("shadow.bezel")}; color: ${tok("color.text.muted")}; cursor: pointer; }
  .view-switch[hidden] + .theme-switch { right: 14px; }
  .theme-switch:hover { color: ${tok("color.text.primary")}; }
  .theme-switch > .ic { width: 19px; height: 19px; }
  /* the sidebar's button under 768px (#1288), at the head's start; the open questions it leads to are counted on it */
  .side-open { position: absolute; top: 9px; left: 12px; z-index: 70; display: grid; place-items: center; width: 44px; height: 40px; padding: 0; border: 0;
    border-radius: ${tok("radius.card")}; background: ${tok("color.surface.cell")}; box-shadow: inset 0 0 0 1px ${tint("color.ink", 10)}; color: ${tok("color.text.primary")}; cursor: pointer; }
  .side-open[hidden], .side-open > i[hidden] { display: none; }
  .side-open > .ic { width: 20px; height: 20px; }
  .side-open > i { position: absolute; right: -5px; top: -5px; box-sizing: border-box; min-width: 18px; height: 18px; padding: 0 5px; border-radius: ${tok("radius.pill")};
    background: ${tok("color.status.warn")}; color: ${tok("color.status.warn-on")}; font: 700 11px/18px ${tok("font.family.sans")}; text-align: center; }
  /* the viewed-full label: over the frame (top: 52px) */
  .full-hint { position: absolute; top: 26px; left: 50%; transform: translate(-50%, -50%); z-index: 60;
    max-width: calc(100vw - 48px); box-sizing: border-box; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
    padding: 7px 16px; border-radius: ${tok("radius.pill")}; pointer-events: none;
    background: ${tok("color.surface.pill")}; box-shadow: ${tok("shadow.pill")};
    color: ${tint("color.text.cool", 72)}; font: 400 13px/1.2 ${tok("font.family.sans")}; letter-spacing: 0.2px; }
  .full-hint[hidden] { display: none; }
  .full-hint b { color: ${tok("color.text.bright")}; font-weight: 600; }
  .full-hint kbd { font: 600 11px ${tok("font.family.mono")}; color: ${tok("color.accent.text")};
    padding: 2px 6px; margin: 0 1px; border-radius: ${tok("radius.key")}; background: ${tint("color.accent.base", 16)}; box-shadow: inset 0 0 0 1px ${tint("color.accent.base", 40)}; }
  /* A CELL'S HEAD MENU (right-click on the head, #133): Hide, Delete */
  .cell-menu { position: fixed; z-index: 1200; display: flex; flex-direction: column; min-width: 120px; padding: 4px;
    border-radius: ${tok("radius.control")}; background: ${tok("color.surface.popup")}; border: 1px solid ${tint("color.ink", 10)};
    box-shadow: ${tok("shadow.toast")}; animation: menu-in ${OVER_IN} ${tok("easing.standard")}; }
  @keyframes menu-in { from { opacity: 0; transform: translateY(-4px); } }
  .cell-menu button { font: 12.5px ${tok("font.family.sans")}; text-align: left; color: ${tok("color.text.primary")}; background: transparent;
    border: 0; border-radius: ${tok("radius.control")}; padding: 5px 10px; cursor: pointer; }
  .cell-menu button:hover { background: ${tint("color.accent.base", 16)}; }
  .cell-menu button[data-intent="delete"] { color: ${tok("color.status.error-text")}; }
  /* the whole page's (the popup's too); a frame's view has its own in its shadow root */
  @media (prefers-reduced-motion: reduce) { *, *::before, *::after { animation: none !important; transition: none !important; } }
`;
