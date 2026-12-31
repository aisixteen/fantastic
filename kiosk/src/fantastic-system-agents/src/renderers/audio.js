// THE AUDIO AGENT's renderer: an ES module the canvas page mounts in
// the frame body's shadow root. `ctx.agent.call(payload)` calls one of the agent's own verbs
// (its `VERBS`); `ctx.agent.on(fn)` gets the agent's events (`state`).
// No other target: a renderer reaches its own agent only.
export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = `
    .view { padding: 14px 16px; font: 13px/1.45 var(--fc-font-family-sans); color: var(--fc-color-text-primary); }
    h2 { margin: 18px 0 4px; font-size: 12px; font-weight: 650; color: var(--fc-color-text-muted); }
    h2:first-child { margin-top: 0; }
    .row { display: flex; align-items: center; gap: 8px; padding: 6px 0; border-bottom: 1px solid var(--fc-color-line-faint); min-width: 0; }
    .grow { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .dim { color: var(--fc-color-text-muted); font-size: 12px; }
    button { font: inherit; font-size: 12px; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 11px; cursor: pointer; }
    button:hover:not(:disabled) { color: var(--fc-color-text-bright); border-color: var(--fc-color-line-strong); }
    button:disabled { opacity: .45; cursor: default; }
    :focus-visible { outline: 2px solid var(--fc-color-accent-base); outline-offset: 1px; }
    .empty { color: var(--fc-color-text-muted); padding: 4px 0; }
    .err { color: var(--fc-color-status-error-text); }
    input[type=range] { flex: 0 1 120px; min-width: 0; accent-color: var(--fc-color-accent-base); }
    .vol { flex: 0 0 38px; text-align: right; font: 12px var(--fc-font-family-mono); color: var(--fc-color-text-muted); }
    button.on { color: var(--fc-color-accent-text); border-color: var(--fc-color-accent-base); }
  `;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = `
  <h2>Outputs</h2>
  <div id="sinks"></div>
  <h2>Inputs</h2>
  <div id="sources"></div>
  <div id="err" class="err"></div>
  `;
  const $ = (id) => ctx.root.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  async function send(msg) {
    const r = await ctx.agent.call(msg);
    $("err").textContent = r && r.error ? r.error : "";
    if (r && !r.error) draw(r);
  }
  function rows(list, empty) {
    if (!list.length) return `<div class="empty">${empty}</div>`;
    return list.map((d) => `<div class="row" data-id="${d.id}">` +
      `<span class="grow" title="${esc(d.name)}">${esc(d.description)}</span>` +
      `<input type="range" min="0" max="1.5" step="0.01" value="${d.volume}">` +
      `<span class="vol">${Math.round(d.volume * 100)}%</span>` +
      `<button data-a="mute" class="${d.muted ? "on" : ""}">${d.muted ? "muted" : "mute"}</button>` +
      `<button data-a="default" class="${d.default ? "on" : ""}"${d.default ? " disabled" : ""}>default</button>` +
      `</div>`).join("");
  }
  function bind(box, list) {
    for (const row of box.querySelectorAll(".row")) {
      const id = Number(row.dataset.id);
      const d = list.find((x) => x.id === id);
      const range = row.querySelector("input");
      range.oninput = () => { row.querySelector(".vol").textContent = `${Math.round(range.value * 100)}%`; };
      range.onchange = () => send({ type: "set_volume", id, volume: Number(range.value) });
      row.querySelector('[data-a="mute"]').onclick = () => send({ type: "set_mute", id, muted: !d.muted });
      row.querySelector('[data-a="default"]').onclick = () => send({ type: "set_default", id });
    }
  }
  function draw(st) {
    if (!st) return;
    if (!st.available) {
      $("sinks").innerHTML = `<div class="empty">${esc(st.why || "not available")}</div>`;
      $("sources").innerHTML = "";
      return;
    }
    $("sinks").innerHTML = rows(st.sinks, "no outputs");
    $("sources").innerHTML = rows(st.sources, "no inputs");
    bind($("sinks"), st.sinks);
    bind($("sources"), st.sources);
  }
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
