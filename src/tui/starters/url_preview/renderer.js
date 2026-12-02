// The URL preview's view: an address bar and an <iframe> on the agent's URL. The
// iframe is this renderer's own (the canvas page frames nothing). Editing this file
// redraws the frame.
export function mount(ctx) {
  ctx.body.innerHTML = `<style>
.wrap{display:flex;flex-direction:column;height:100%;font:13px system-ui;color:#ddd}
.bar{display:flex;gap:6px;padding:6px}
.bar input{flex:1;min-width:0;font:inherit;padding:4px 6px}
iframe{flex:1;width:100%;border:0;background:#fff}
</style>
<div class="wrap"><div class="bar"><input id="u" placeholder="https://…"><button id="go">open</button></div>
<iframe id="f" src="about:blank"></iframe></div>`;
  const frame = ctx.root.getElementById("f");
  const input = ctx.root.getElementById("u");
  const show = (url) => {
    if (typeof url !== "string" || url === "") return;
    input.value = url;
    if (frame.getAttribute("src") !== url) frame.setAttribute("src", url);
  };
  const open = async () => {
    const r = await ctx.agent.call({ type: "open", url: input.value.trim() });
    if (r && r.error) input.title = r.error;
  };
  ctx.root.getElementById("go").onclick = open;
  input.onkeydown = (e) => {
    if (e.key === "Enter") open();
  };
  ctx.agent.call({ type: "url" }).then((r) => show(r && r.url));
  return ctx.agent.on((ev) => {
    if (ev && ev.type === "url") show(ev.url);
  });
}
