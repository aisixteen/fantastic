// The view of a program agent whose renderer cannot be read: the text that says why.
export function mount(ctx) {
  const said = ctx.body.ownerDocument.createElement("p");
  said.style.cssText =
    "margin:0;padding:12px;font:13px/1.45 var(--fc-font-family-sans,system-ui,sans-serif);color:var(--fc-color-text-muted,inherit);overflow-wrap:anywhere";
  said.textContent = "{text}";
  ctx.body.append(said);
}
