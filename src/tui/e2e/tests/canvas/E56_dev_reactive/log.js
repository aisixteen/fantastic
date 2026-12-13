export function mount(ctx) {
  ctx.body.innerHTML = '<h3>__TITLE__</h3><pre id="l"></pre>';
  let job = null; const lines = {};
  const show = () => { ctx.root.getElementById('l').textContent = job === null ? '' : (lines[job] || ''); };
  return ctx.bus.on('__ID__', (p) => { if (!p) return;
    if (p.type === 'job') { job = p.job_id; show(); }
    else if (p.type === 'done') { lines[p.job_id] = p.lines.map((l) => l + '\n').join('') + '[exit ' + p.exit_code + ']\n'; if (p.job_id === job) show(); } });
}
