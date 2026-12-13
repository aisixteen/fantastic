export function mount(ctx) {
  ctx.body.innerHTML = '<h3>Controls</h3><button id="b">Build</button> <button id="r">Run</button> <button id="s">Stop</button>';
  const $ = (id) => ctx.root.getElementById(id);
  let buildJob = null; let runJob = null; let running = false;
  $('b').onclick = async () => { const r = await ctx.agent.call({type: 'build'}); buildJob = r && r.job_id; ctx.bus.post('buildlog', {type: 'job', job_id: buildJob}); ctx.bus.post('status', {type: 'state', s: 'building'}); };
  $('r').onclick = async () => { const r = await ctx.agent.call({type: 'run'}); runJob = r && r.job_id; running = true; ctx.bus.post('runlog', {type: 'job', job_id: runJob}); ctx.bus.post('status', {type: 'state', s: 'running', job: runJob}); ctx.bus.post('app', {type: 'reload'}); };
  $('s').onclick = async () => { if (runJob !== null) await ctx.agent.call({type: 'stop', job_id: runJob}); };
  return ctx.agent.on((ev) => { if (!ev || ev.type !== 'job_done') return;
    // a short job can end before its starting call has answered: every log keeps every job's exit by id
    ctx.bus.post('buildlog', {...ev, type: 'done'}); ctx.bus.post('runlog', {...ev, type: 'done'});
    if (ev.job_id === buildJob && !running) ctx.bus.post('status', {type: 'state', s: 'built'});
    if (ev.job_id === runJob) { running = false; ctx.bus.post('status', {type: 'state', s: 'stopped'}); } });
}
