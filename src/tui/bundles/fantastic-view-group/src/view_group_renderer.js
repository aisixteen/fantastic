// THE VIEW GROUP's view (#1099): the page's dock view over this agent's `layout` (its reflect,
// then each `layout` event). Everything it draws, and every drag, is `ctx.page.dock`.
export function mount(ctx) {
  return ctx.page.dock(ctx);
}
