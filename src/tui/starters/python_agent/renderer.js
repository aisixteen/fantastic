// The starter's view: an ES module the page mounts in this agent's frame.
// ctx.agent.call(payload) reaches agent.py's web handlers (fa.serve(..., web={...}));
// ctx.agent.on(fn) sees every fa.emit of this agent; ctx.reflect is its reflect, read by
// the page; ctx.fit() sizes the frame to what the body draws; ctx.page.gl(ctx, source)
// runs a gl source in the page's shared scene. Editing this file redraws the frame.
export function mount(ctx) {
  ctx.body.innerHTML = `<style>.py{font:14px system-ui;color:#ddd;padding:12px} button{margin-right:6px}</style>
<div class="py"><h3>python agent</h3>
<button id="h">hello</button><button id="c">count</button>
<pre id="out"></pre></div>`;
  const out = ctx.root.getElementById("out");
  ctx.root.getElementById("h").onclick = async () => {
    const r = await ctx.agent.call({ type: "hello" });
    out.textContent = JSON.stringify(r);
  };
  ctx.root.getElementById("c").onclick = () => ctx.agent.call({ type: "count" });
  return ctx.agent.on((ev) => {
    if (ev && ev.type === "count") out.textContent = "count = " + ev.count;
  });
}
