export function mount(ctx) {
  ctx.body.innerHTML = "<h2>Mixer</h2><pre id='c'>{}</pre>";
  const c = ctx.root.getElementById('c');
  ctx.agent.call({type: 'state'}).then((r) => { if (r && r.counts) c.textContent = JSON.stringify(r.counts); });
  return ctx.agent.on((ev) => { if (ev && ev.type === 'counts') c.textContent = JSON.stringify(ev.counts); });
}
