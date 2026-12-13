// THE RENDERER OF A CANVAS shown on another canvas: its name, and a link that opens it
// in its own page. The canvas page draws the opened canvas itself; this is only the
// frame of a nested one.
export function mount(ctx) {
  const box = document.createElement("div");
  box.className = "canvas-link";
  const name = document.createElement("div");
  name.className = "name";
  name.textContent = ctx.id;
  const open = document.createElement("a");
  open.className = "open";
  open.href = "index.html?canvas=" + encodeURIComponent(ctx.id);
  open.textContent = "open";
  box.append(name, open);
  ctx.body.append(box);
  let live = true;
  ctx.agent.call({ type: "state" }).then((s) => {
    if (live && s && typeof s.display_name === "string") name.textContent = s.display_name;
  });
  return () => {
    live = false;
    box.remove();
  };
}
