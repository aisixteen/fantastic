export function mount(ctx) {
  ctx.body.innerHTML = __HTML__;
  const IN = __INPUTS__;
  for (const fn in IN) ctx.root.getElementById('b_' + fn).onclick = async () => {
    const out = ctx.root.getElementById('out_' + fn);
    out.textContent = '…';
    const r = await ctx.agent.call({type: 'run', fn, input: IN[fn]});
    out.textContent = r && r.line !== undefined ? r.line : JSON.stringify(r);
  };
}
