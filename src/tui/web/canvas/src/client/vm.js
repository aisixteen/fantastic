import { batch, computed, effect, signal, untracked } from "@preact/signals-core";

// MVVM WITH SIGNALS (#1100): every view of the page, and every agent's renderer, is a VIEW-MODEL
// and a VIEW.
//
// THE VIEW-MODEL is a class with no DOM in it (no `document`, no `window`, no timers of its own):
//   inputs     writable signals: what the kernel told it (a reply, a watch event) and what the
//              person picked; set through its commands, by a test directly
//   outputs    `computed`s over the inputs: everything the view shows; nobody writes them
//   commands   methods: the person's verbs. A command changes inputs by the view-model's rules
//              and sends the agent's verbs through the injected kernel; the reply and the events
//              that follow come back as inputs. Nothing waits on them (#795): a command returns
//              at once, and what it sent lands when it lands
//   services   injected through the constructor: `kernel` (the agent's calls and watches, or the
//              page's), `clock`, `storage`; the fakes in `tests/testkit.js` stand in for them
//   dispose()  ends every watch and effect it took (`own`)
//
// THE VIEW is `view(root, vm, render)`: `render(root, vm)` runs inside `effect()`, reads the
// view-model's signals and writes the DOM; it runs again when a signal it read changes. Its
// handlers call the view-model's commands and nothing else, and it keeps no state of its own.
// It marks what tests drive with `data-agent` and `data-part` ids on the LEAVES (#921), never by
// class, element type or nesting.
//
// A view-model is fed only by replies and watch events: what it shows is what the kernel said.

export { batch, computed, effect, signal, untracked };

export class ViewModel {
  #offs = [];
  #gone = false;

  /** Keep `off` (a watch's end, an effect's dispose) until `dispose()`; returns it. */
  own(off) {
    if (this.#gone) {
      off();
      return off;
    }
    this.#offs.push(off);
    return off;
  }

  /** An effect owned by this view-model (ended by `dispose()`). */
  effect(fn) {
    return this.own(effect(fn));
  }

  /** True once disposed: a reply that lands after it changes nothing. */
  get disposed() {
    return this.#gone;
  }

  /** End every watch and effect the view-model took. Twice is once. */
  dispose() {
    if (this.#gone) return;
    this.#gone = true;
    for (const off of this.#offs.splice(0).reverse()) {
      try {
        off();
      } catch (e) {
        console.error("[vm] a dispose threw:", e);
      }
    }
  }
}

/** Draw `vm` into `root`: `render(root, vm)` in an effect, again on every change of a signal it
 *  read. Returns the unmount (the effect's dispose). */
export function view(root, vm, render) {
  return effect(() => {
    render(root, vm);
  });
}
