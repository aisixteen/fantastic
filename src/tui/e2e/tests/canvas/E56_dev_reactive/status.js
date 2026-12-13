export function mount(ctx) {
  ctx.body.innerHTML = '<h3>Status</h3><p id="s">idle</p>';
  return ctx.bus.on('status', (p) => { if (p && p.type === 'state') ctx.root.getElementById('s').textContent = p.s; });
}
