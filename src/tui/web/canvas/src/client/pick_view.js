import { ReadingVM, el, head, refusalOf, refused } from "./agent_view.js";
import { batch, signal } from "./vm.js";

// THE VIEW OF AN AGENT WHOSE RECORD PICKS ONE OF ITS LIST BY NAME (#1462, #1463): the skin's and the background's. It is
// a small view (`agent_view.js`) whose choices are buttons: a press writes the name into the agent's record, the one
// way a pick is made, and the view and the page both follow the agent's own `agent_updated`.
//
// The `shape` of such a view answers at least {picked, used, note}: `picked` the name the record holds ("": none),
// `used` the name in use (the default when none is picked), `note` its note.

/** The parts of the choices, for the tests' driver. */
export const PARTS = ["pick:", "in-use"];

//   inputs     those of `ReadingVM`, and failed ({name, why}: the last pick, when it was refused; null)
//   commands   pick(name)
//   services   agent (+ update)
export class PickVM extends ReadingVM {
  failed = signal(null);
  #last = 0;
  /** the writes on their way, and the last name written that no reading showed yet */
  #going = 0;
  #written = null;

  /** `field`: the record's field that holds the pick. */
  constructor(ctx, { field, shape }) {
    super(ctx, { shape, events: ["agent_updated"] });
    this.field = field;
  }

  /** A reading. With another pick than the last one: what was refused before it is past. */
  took(reply) {
    const was = this.shown.peek()?.picked;
    batch(() => {
      super.took(reply);
      if (this.#going === 0 || this.shown.peek()?.picked === this.#written) this.#written = null;
      if (this.shown.peek()?.picked !== was) this.failed.value = null;
    });
  }

  /** Write `name` into the agent's record, unless it is there and no other pick is on its way. */
  pick(name) {
    if (this.#written === null && this.#going === 0 && this.shown.peek()?.picked === name) return Promise.resolve();
    const mine = ++this.#last;
    this.#going++;
    this.#written = name;
    this.failed.value = null;
    return this.agent
      .update({ [this.field]: name })
      .catch((e) => ({ error: String(e?.message ?? e) }))
      .then((reply) => {
        const why = refusalOf(reply);
        this.#going--;
        if (!this.disposed && mine === this.#last && why !== "") this.failed.value = { name, why };
      });
  }
}

/** The first line of the view, and the refusal of the last pick under it. */
export const pickHead = (s, vm) => [
  head({ title: s.used, sub: s.note, pills: [s.picked === "" ? { key: "pick", text: "Default" } : { key: "pick", text: "Picked", tone: "ok" }] }),
  vm.failed.value === null ? null : refused(`${vm.failed.value.name} could not be picked.`, vm.failed.value.why),
];

/** The button that picks `name`: `kids` what it shows; `s` the shape, `cls` its look: `pk-card`, or `pk-chip`, which
 *  shows less than the name and says it whole to a screen reader. */
export const pickButton = (name, s, vm, cls, ...kids) =>
  el("button", { class: cls, type: "button", part: `pick:${name}`, "aria-pressed": String(name === s.used), "aria-label": cls === "pk-chip" ? name : null, onclick: () => void vm.pick(name) }, ...kids);

/** The mark of the choice in use, in words. */
export const inUse = (name, s) => (name === s.used ? el("span", { class: "pk-used", part: "in-use" }, "In use") : null);

export const PICK_CSS = `
.av-head .av-pill{font-family:var(--fc-font-family-sans);font-weight:600}
.pk-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(min(100%,250px),1fr));gap:12px}
.av .pk-card{display:flex;align-items:flex-start;gap:12px;min-width:0;padding:12px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-bubble);box-shadow:var(--fc-shadow-bubble);text-align:left}
.pk-text{flex:1;min-width:0}
.pk-text>span{display:block}
.pk-name{font-weight:600;color:var(--fc-color-text-bright);overflow-wrap:anywhere}
.pk-note{color:var(--fc-color-text-muted);font-size:12px;line-height:1.45;overflow-wrap:anywhere}
.pk-line{display:flex!important;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:2px 8px}
.pk-used{color:var(--fc-color-text-bright);font-size:11px;font-weight:600;white-space:nowrap}
.pk-used::before{content:"";display:inline-block;width:9px;height:5px;margin:0 6px 3px 0;border:solid var(--fc-color-accent-base);border-width:0 0 2px 2px;transform:rotate(-45deg)}
.av button.pk-card:hover{box-shadow:var(--fc-shadow-bubble),inset 0 0 0 1px var(--fc-color-line-strong)}
.pk-chips{display:flex!important;flex-wrap:wrap;gap:6px;margin-top:8px}
.av .pk-chip{min-height:28px;padding:3px 12px;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.av button.pk-chip:hover{box-shadow:inset 0 0 0 1px var(--fc-color-line-strong)}
.av button.pk-card[aria-pressed=true]{box-shadow:var(--fc-shadow-bubble),inset 0 0 0 2px var(--fc-color-accent-base)}
.av button.pk-chip[aria-pressed=true]{box-shadow:inset 0 0 0 2px var(--fc-color-accent-base);color:var(--fc-color-text-bright);font-weight:600}
`;
