import { tint, tok } from "../skin/css.js";

// THE FILE TREE'S STYLE — every colour, radius and font through the skin's
// tokens. Injected once, with the first tree.

const CSS = `
  .side { height: 100%; overflow-y: auto; box-sizing: border-box; padding: 8px 0 6px; display: flex; flex-direction: column;
    color: ${tint("color.text.cool", 85)}; font: 12px ${tok("font.family.mono")}; }
  .side ul { list-style: none; margin: 0; padding: 0; }
  .side li { display: flex; gap: 8px; padding: 4px 14px; cursor: pointer; }
  .side li:hover { background: ${tint("color.accent.base", 16)}; }
  .side li .nm { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .side li .ct { color: ${tint("color.text.cool", 45)}; }
  .side .agent.viewed { background: ${tint("color.accent.base", 18)}; }
  .files-view { height: 100%; box-sizing: border-box; padding: 2px 8px 0; display: flex; flex-direction: column; overflow: hidden;
    color: ${tok("color.text.primary")}; font: 13px/1.5 ${tok("font.family.sans")}; }
  .files-view .ft-head { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 12px; padding: 0 4px 8px; color: ${tok("color.text.muted")}; }
  .files-view .ft-new { color: ${tok("color.status.warn-text")}; font-weight: 600; cursor: pointer; }
  .files-view .ft-new[hidden] { display: none; }
  .files-view .ft-note { flex: none; padding: 4px 10px; border-radius: ${tok("radius.control")}; color: ${tok("color.status.warn-text")}; background: ${tint("color.status.warn", 10)}; }
  .files-view .ft-note[hidden] { display: none; }
  .files-view .ft-filter { flex: 1 1 100%; box-sizing: border-box; height: 34px; border: 0; outline: none; background: ${tint("color.ink", 8)};
    color: inherit; font: inherit; padding: 0 12px; border-radius: ${tok("radius.card")}; }
  .files-view .ft-filter:focus { box-shadow: 0 0 0 2px ${tok("color.accent.base")}; }
  .files-view .ft-filter::placeholder { color: ${tok("color.text.muted")}; opacity: 1; }
  .files-view ul.ft-tree { flex: 1; min-height: 0; overflow-y: auto; scrollbar-width: thin; list-style: none; margin: 0; padding: 0 0 10px; outline: none; }
  .files-view .ft-row { display: flex; align-items: center; gap: 7px; padding: 3px 10px; border-radius: ${tok("radius.control")}; cursor: pointer; white-space: nowrap; }
  .files-view .ft-row:hover { background: ${tint("color.ink", 7)}; }
  .files-view .ft-row.sel { background: ${tint("color.accent.base", 22)}; }
  /* the rows marked for a drag (#134, #135): Shift-click a range, ⌘/Ctrl-click one */
  .files-view .ft-row.marked { background: ${tint("color.accent.base", 16)}; box-shadow: inset 2px 0 0 ${tok("color.accent.base")}; }
  .files-view ul.ft-tree:focus-visible .ft-row.cur { box-shadow: inset 0 0 0 1.5px ${tok("color.accent.base")}; }
  .files-view .ft-row .tw { width: 10px; cursor: pointer; color: ${tok("color.text.muted")}; }
  .files-view .ft-row .gl { width: 14px; text-align: center; color: ${tok("color.text.muted")}; }
  .files-view .ft-row .nm { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .files-view .ft-row .nm .id, .files-view .ft-row .ct, .files-view .ft-row .st { color: ${tok("color.text.muted")}; }
  .files-view .ft-row .go, .files-view .ft-row .del { display: none; padding: 0 4px; cursor: pointer; }
  .files-view .ft-row .go { color: ${tok("color.accent.text")}; }
  .files-view .ft-row .del { color: ${tok("color.status.error-text")}; }
  .files-view .ft-row:hover .go, .files-view .ft-row:hover .del { display: inline; }
  /* the project's own folder, in its accent */
  .files-view .ft-row.fantastic .nm, .files-view .ft-row.fantastic .gl { color: ${tok("color.tree.fantastic")}; }
  .files-view .ft-row.agent.unloaded { opacity: 0.7; }
  .files-view .ft-row.agent.has-cell .gl { color: ${tok("color.accent.text")}; }
  /* HIDDEN (#133): its agent runs, its cells are off their views — a pick shows it */
  .files-view .ft-row.agent.hidden .nm { color: ${tok("color.text.muted")}; }
  .files-view .ft-row.agent.hidden::after { content: "hidden"; font-size: 12px; color: ${tok("color.text.muted")}; }
  .files-view .ft-row.agent.viewed .nm { font-weight: 600; }
  .files-view .ft-row.fresh .ct { color: ${tok("color.status.warn-text")}; font-weight: 600; }
  .files-view .ft-row.err .st { color: ${tok("color.status.error-text")}; }
  .files-view .ft-group { padding: 12px 10px 4px; font-size: 12.5px; color: ${tok("color.text.muted")}; cursor: default; }
`;

/** The style in the document, or in the shadow root `where` is drawn in (the page's CSS stops at a shadow root). */
export function ensureFilesStyle(where) {
  const root = where?.getRootNode();
  const shadow = root !== undefined && "host" in root ? (root) : null;
  if (shadow !== null) {
    if (shadow.querySelector("style[data-id='fantastic-files-style']") !== null) return;
    const s = document.createElement("style");
    s.dataset["id"] = "fantastic-files-style";
    s.textContent = CSS;
    shadow.prepend(s);
    return;
  }
  if (document.getElementById("fantastic-files-style")) return;
  const s = document.createElement("style");
  s.id = "fantastic-files-style";
  s.textContent = CSS;
  document.head.appendChild(s);
}
