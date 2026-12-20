// THE VIEW GROUP's view (#1099): the page's dock view over this agent's `layout` (its reflect,
// then each `layout` event). Everything it draws, and every drag, is `ctx.page.dock`: no view-model
// of its own here, it delegates to the dock's (`dock_vm.js`, #1100).
export function mount(ctx) {
  return ctx.page.dock(ctx);
}
