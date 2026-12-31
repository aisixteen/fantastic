// THE DISPLAYS AGENT's renderer: an ES module the canvas page mounts in
// the frame body's shadow root. `ctx.agent.call(payload)` calls one of the agent's own verbs
// (its `VERBS`); `ctx.agent.on(fn)` gets the agent's events (`state`).
// No other target: a renderer reaches its own agent only.
export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = `
    .view { padding: 14px 16px; font: 13px/1.45 var(--fc-font-family-sans); color: var(--fc-color-text-primary); }
    h2 { margin: 18px 0 4px; font-size: 12px; font-weight: 650; color: var(--fc-color-text-muted); }
    h2:first-child { margin-top: 0; }
    .row { display: flex; align-items: center; gap: 8px; padding: 6px 0; border-bottom: 1px solid var(--fc-color-line-faint); min-width: 0; flex-wrap: wrap; }
    .grow { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .dim { color: var(--fc-color-text-muted); font-size: 12px; }
    code { font: 12px var(--fc-font-family-mono); }
    button, select { font: inherit; font-size: 12px; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 11px; cursor: pointer; }
    button:hover:not(:disabled) { color: var(--fc-color-text-bright); border-color: var(--fc-color-line-strong); }
    option { color: var(--fc-color-text-primary); background: var(--fc-color-surface-popup); }
    input[type=range] { flex: 1 1 auto; min-width: 0; accent-color: var(--fc-color-accent-base); }
    :focus-visible { outline: 2px solid var(--fc-color-accent-base); outline-offset: 1px; }
    .empty { color: var(--fc-color-text-muted); padding: 4px 0; }
    .err { color: var(--fc-color-status-error-text); }
  `;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = `
  <h2>Outputs</h2>
  <div id="outputs"></div>
  <h2>Brightness</h2>
  <div id="light"></div>
  <div id="err" class="err"></div>
  `;
  const $ = (id) => ctx.root.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  const TRANSFORMS = ["normal", "90", "180", "270", "flipped", "flipped-90", "flipped-180", "flipped-270"];
  const send = async (msg) => { const r = await ctx.agent.call(msg); $("err").textContent = r && r.error ? r.error : ""; };
  const hz = (m) => (m.refresh_mhz / 1000).toFixed(2);
  let held = null;
  // a redraw would close an open list: wait until the control loses focus
  function draw(st) {
    if (!st) return;
    if (ctx.root.activeElement && ["SELECT", "INPUT"].includes(ctx.root.activeElement.tagName)) { held = st; return; }
    held = null;
    if (!st.available) {
      $("outputs").innerHTML = `<div class="empty">${esc(st.why || "not available")}</div>`;
      $("light").innerHTML = "";
      return;
    }
    $("outputs").innerHTML = st.outputs.length ? st.outputs.map((o, i) =>
      `<div class="row"><code class="grow">${esc(o.name)}</code><span class="dim">${esc([o.make, o.model].filter(Boolean).join(" "))}</span>` +
      `<button data-p="${i}">${o.enabled ? "turn off" : "turn on"}</button></div>` +
      (o.enabled ? `<div class="row"><select data-m="${i}">${o.modes.map((m, j) => `<option value="${j}"${m.current ? " selected" : ""}>${m.width}x${m.height} @ ${hz(m)}</option>`).join("")}</select>` +
      `<select data-t="${i}">${TRANSFORMS.map((t) => `<option${t === o.transform ? " selected" : ""}>${t}</option>`).join("")}</select>` +
      `<span class="dim">scale</span><select data-s="${i}">${[0.5, 0.75, 1, 1.25, 1.5, 2, 3].map((s) => `<option${s === o.scale ? " selected" : ""}>${s}</option>`).join("")}</select></div>` : "")).join("") : `<div class="empty">no outputs</div>`;
    const out = (el) => st.outputs[Number(el.dataset.p ?? el.dataset.m ?? el.dataset.t ?? el.dataset.s)];
    for (const b of $("outputs").querySelectorAll("[data-p]")) b.onclick = () => send({ type: "set_output", name: out(b).name, enabled: !out(b).enabled });
    for (const s of $("outputs").querySelectorAll("[data-m]")) s.onchange = () => { const m = out(s).modes[Number(s.value)]; send({ type: "set_output", name: out(s).name, mode: { width: m.width, height: m.height, refresh_mhz: m.refresh_mhz } }); };
    for (const s of $("outputs").querySelectorAll("[data-t]")) s.onchange = () => send({ type: "set_output", name: out(s).name, transform: s.value });
    for (const s of $("outputs").querySelectorAll("[data-s]")) s.onchange = () => send({ type: "set_output", name: out(s).name, scale: Number(s.value) });
    $("light").innerHTML = st.backlight
      ? `<div class="row"><span class="dim">${esc(st.backlight.name)}</span><input type="range" min="0" max="100" value="${Math.round(st.backlight.value * 100)}"></div>`
      : `<div class="empty">no backlight</div>`;
    const r = $("light").querySelector("input");
    if (r) r.onchange = () => send({ type: "set_brightness", value: Number(r.value) / 100 });
  }
  ctx.root.addEventListener("focusout", () => setTimeout(() => { if (held) draw(held); }, 0));
  // the first read answers what was so when it was asked: an event told since is newer
  let told = false;
  const off = ctx.agent.on((ev) => {
    if (!ev || ev.type !== "state" || !ev.state) return;
    told = true;
    draw(ev.state);
  });
  ctx.agent.call({ type: "state" }).then((st) => { if (!told) draw(st); });
  return () => off();
}
