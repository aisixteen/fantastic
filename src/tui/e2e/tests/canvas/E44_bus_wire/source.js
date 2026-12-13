export function mount(ctx) {
  ctx.body.innerHTML = "<h2>NAME</h2><button id='hit'>hit</button>";
  ctx.root.getElementById('hit').onclick = () => ctx.agent.call({type: 'hit'});
}
