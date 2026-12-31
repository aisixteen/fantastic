// THE SKIN AGENT'S renderer (`export function mount(ctx)`, #1462): its stock skins, each with its colours, and the one in
// use marked. A press picks one: its name goes into the agent's record, and the page, which follows the agent, wears it.
//
// The list and the pick are the agent's reflect. The colours of a skin are its own tokens, set as the same custom
// properties on its sample only: nothing here writes a colour. The line around a sample is of the text it stands in. What the page's own skin does with the reflect
// (`skin_vm.js`) is used, not repeated.
import { el, empty, mountView, section } from "@fantastic/client/agent_view.js";
import { PICK_CSS, PickVM, inUse, pickButton, pickHead } from "@fantastic/client/pick_view.js";
import { cssName } from "@fantastic/skin/schema.js";
import { shownSkin, stockOf } from "@fantastic/skin/skin_vm.js";
import { compileSkin } from "@fantastic/skin/tokens.js";

export const PARTS = ["sample:"];

// pure

/** The tokens a sample is drawn with. */
export const SAMPLE = ["color.page.bg", "color.surface.cell", "color.surface.cell-lit", "color.line.button", "color.text.bright", "color.text.muted", "color.accent.base", "color.status.ok", "color.status.warn", "color.status.error"];

/** A skin's own values of the sample's tokens, as a style; "" for a skin that does not compile (the page refuses it too). */
export function sampleOf(tokens) {
  const c = compileSkin(tokens);
  return c.ok ? SAMPLE.map((p) => `${cssName(p)}:${c.skin.css.get(p)}`).join(";") : "";
}

/** What the view shows of the skin agent's reflect; `backdrop`: the tab's. */
export function skinShape(r, backdrop) {
  const used = shownSkin(r, backdrop);
  const skins = (stockOf(r) ?? []).map((s) => ({ name: s.name, note: typeof s.note === "string" ? s.note : "", sample: sampleOf(s.tokens) }));
  return { picked: typeof r["skin"] === "string" ? r["skin"] : "", used, note: skins.find((s) => s.name === used)?.note ?? "", skins };
}

// end pure

export class SkinViewVM extends PickVM {
  constructor(ctx) {
    super(ctx, { field: "skin", shape: (r) => skinShape(r) });
  }
}

/** A skin at a glance: a cell of its on its page. */
const sample = (s) =>
  el(
    "span",
    { class: "sk", part: `sample:${s.name}`, style: s.sample, "aria-hidden": "true" },
    s.sample === "" ? null : el("span", { class: "sk-cell" }, el("i", { class: "sk-title" }), el("i", { class: "sk-text" }), el("span", { class: "sk-dots" }, ["accent", "ok", "warn", "error"].map((d) => el("i", { class: d })))),
  );

export function draw(s, vm) {
  const card = (k) =>
    pickButton(k.name, s, vm, "pk-card", sample(k), el("span", { class: "pk-text" }, el("span", { class: "pk-line" }, el("span", { class: "pk-name" }, k.name), inUse(k.name, s)), el("span", { class: "pk-note" }, k.note)));
  return [
    ...pickHead(s, vm),
    section({ key: "skins", title: "Skins", count: s.skins.length }, s.skins.length === 0 ? empty("This agent lists no skin.") : el("div", { class: "pk-grid" }, s.skins.map(card))),
  ];
}

const CSS = `
.sk{flex:none;display:block;width:84px;height:60px;padding:9px 9px 0;border-radius:var(--fc-radius-control);background:var(--fc-color-page-bg);box-shadow:inset 0 0 0 1px var(--fc-color-line-button);outline:1px solid color-mix(in srgb,currentColor 25%,transparent);overflow:hidden}
.sk-cell{display:block;height:100%;padding:8px;border-radius:var(--fc-radius-control) var(--fc-radius-control) 0 0;background:linear-gradient(158deg,var(--fc-color-surface-cell-lit) 0,var(--fc-color-surface-cell) 100%);box-shadow:0 0 0 1px var(--fc-color-line-button)}
.sk i{display:block;border-radius:var(--fc-radius-pill)}
.sk-title{width:30px;height:4px;background:var(--fc-color-text-bright)}
.sk-text{width:44px;height:3px;margin-top:5px;background:var(--fc-color-text-muted)}
.sk-dots{display:flex;gap:5px;margin-top:8px}
.sk-dots i{width:9px;height:9px}
.sk-dots .accent{background:var(--fc-color-accent-base)}
.sk-dots .ok{background:var(--fc-color-status-ok)}
.sk-dots .warn{background:var(--fc-color-status-warn)}
.sk-dots .error{background:var(--fc-color-status-error)}
`;

export const mount = (ctx) => mountView(ctx, new SkinViewVM(ctx), draw, PICK_CSS + CSS);
