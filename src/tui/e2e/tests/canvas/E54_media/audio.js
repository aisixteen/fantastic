export function mount(ctx) {
  ctx.body.innerHTML = "<p id='s'>?</p>";
  const a = new AudioContext(); const o = a.createOscillator(); const g = a.createGain(); g.gain.value = 0;
  o.connect(g).connect(a.destination); o.start();
  const t = setInterval(() => { ctx.root.getElementById('s').textContent = a.state; }, 300);
  return () => { clearInterval(t); a.close(); };
}
