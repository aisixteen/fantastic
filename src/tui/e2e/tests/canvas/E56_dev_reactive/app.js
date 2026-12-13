export function mount(ctx) {
  ctx.body.innerHTML = '<h3>App</h3><iframe id="f" style="width:100%;height:120px" src="about:blank"></iframe>';
  // the server starts after `dev run` has answered: ask until it answers, then load the frame
  return ctx.bus.on('app', async (p) => { if (p && p.type === 'reload') {
    const url = 'http://127.0.0.1:__PORT__/';
    for (let end = Date.now() + 15000; Date.now() < end; ) {
      try { await fetch(url, {mode: 'no-cors', cache: 'no-store'}); break; } catch (e) { await new Promise((r) => setTimeout(r, 100)); }
    }
    ctx.root.getElementById('f').src = url + '?' + Date.now(); } });
}
