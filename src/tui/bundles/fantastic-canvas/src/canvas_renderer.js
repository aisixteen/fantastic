// THE RENDERER OF A CANVAS shown on another canvas: its name, and a link that opens it
// in its own page. The canvas page draws the opened canvas itself; this is only the
// frame of a nested one.
// MVVM (#1100): `CanvasCellVM` holds the canvas's name (its id until its `state` reply names it);
// `render` draws the name; the link is fixed by the id.
import { ViewModel, signal, view } from "@fantastic/client/vm.js";

const CSS = `
  .canvas-link { box-sizing: border-box; width: 100%; height: 100%; min-height: 96px; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 12px; padding: 16px; text-align: center; font: 13px/1.45 var(--fc-font-family-sans); color: var(--fc-color-text-primary); }
  .canvas-link .name { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font: 600 15px var(--fc-font-family-sans); }
  .canvas-link .open { font-size: 12px; text-decoration: none; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 16px; cursor: pointer; }
  .canvas-link .open:hover { background: var(--fc-color-surface-hover); border-color: var(--fc-color-line-strong); }
`;

//   inputs     name (the id, then the `state` reply's display_name)
//   commands   read()
//   services   agent (ctx.agent: call), id
export class CanvasCellVM extends ViewModel {
  name = signal("");

  constructor({ agent, id }) {
    super();
    this.agent = agent;
    this.id = id;
    this.name.value = id;
    void this.read();
  }

  /** The canvas's `state` again: its display name, when it has one. */
  read() {
    return this.agent.call({ type: "state" }).then(
      (s) => {
        if (!this.disposed && s && typeof s.display_name === "string") this.name.value = s.display_name;
      },
      () => {},
    );
  }
}

/** The view: the name over an Open link to the canvas's own page. */
export function render(root, vm) {
  const name = document.createElement("div");
  name.className = "name";
  name.textContent = vm.name.value;
  const open = document.createElement("a");
  open.className = "open";
  open.href = "index.html?canvas=" + encodeURIComponent(vm.id);
  open.textContent = "Open";
  root.replaceChildren(name, open);
}

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const box = document.createElement("div");
  box.className = "canvas-link";
  ctx.body.append(box);
  const vm = new CanvasCellVM({ agent: ctx.agent, id: ctx.id });
  const off = view(box, vm, render);
  return () => {
    off();
    vm.dispose();
    box.remove();
    style.remove();
  };
}
