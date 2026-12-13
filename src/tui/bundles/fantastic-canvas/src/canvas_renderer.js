// THE RENDERER OF A CANVAS shown on another canvas: its name, and a link that opens it
// in its own page. The canvas page draws the opened canvas itself; this is only the
// frame of a nested one.
const CSS = `
  .canvas-link { box-sizing: border-box; width: 100%; height: 100%; min-height: 96px; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 12px; padding: 16px; text-align: center; font: 13px/1.45 var(--fc-font-family-sans); color: var(--fc-color-text-primary); }
  .canvas-link .name { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font: 600 15px var(--fc-font-family-sans); }
  .canvas-link .open { font-size: 12px; text-decoration: none; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 16px; cursor: pointer; }
  .canvas-link .open:hover { background: var(--fc-color-surface-hover); border-color: var(--fc-color-line-strong); }
`;

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const box = document.createElement("div");
  box.className = "canvas-link";
  const name = document.createElement("div");
  name.className = "name";
  name.textContent = ctx.id;
  const open = document.createElement("a");
  open.className = "open";
  open.href = "index.html?canvas=" + encodeURIComponent(ctx.id);
  open.textContent = "Open";
  box.append(name, open);
  ctx.body.append(box);
  let live = true;
  ctx.agent.call({ type: "state" }).then((s) => {
    if (live && s && typeof s.display_name === "string") name.textContent = s.display_name;
  });
  return () => {
    live = false;
    box.remove();
    style.remove();
  };
}
