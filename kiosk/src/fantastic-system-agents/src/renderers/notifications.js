// THE NOTIFICATIONS AGENT's renderer: an ES module the canvas page mounts in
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
    .item { padding: 6px 0; border-bottom: 1px solid var(--fc-color-line-faint); }
    .item .row { border-bottom: 0; padding: 0; }
    .item.quiet { opacity: .5; }
    .item.critical b { color: var(--fc-color-status-error-text); }
    button { font: inherit; font-size: 12px; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 11px; cursor: pointer; }
    button:hover:not(:disabled) { color: var(--fc-color-text-bright); border-color: var(--fc-color-line-strong); }
    :focus-visible { outline: 2px solid var(--fc-color-accent-base); outline-offset: 1px; }
    .empty { color: var(--fc-color-text-muted); padding: 4px 0; }
    .err { color: var(--fc-color-status-error-text); }
  `;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = `
  <h2>Notifications</h2>
  <div id="line" class="row"></div>
  <div id="items"></div>
  <div id="err" class="err"></div>
  `;
  const $ = (id) => ctx.root.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  const send = async (msg) => { const r = await ctx.agent.call(msg); $("err").textContent = r && r.error ? r.error : ""; };
  function draw(st) {
    if (!st) return;
    if (!st.available) {
      $("line").innerHTML = `<span class="empty">${esc(st.why || "not available")}</span>`;
      $("items").innerHTML = "";
      return;
    }
    $("line").innerHTML = `<span class="grow dim">${esc(st.server)} · ${st.items.length} shown</span>` +
      `<button id="dnd">do not disturb: ${st.do_not_disturb ? "on" : "off"}</button><button id="all">dismiss all</button>`;
    $("dnd").onclick = () => send({ type: "set_dnd", on: !st.do_not_disturb });
    $("all").onclick = () => send({ type: "dismiss_all" });
    $("items").innerHTML = st.items.length ? st.items.slice().reverse().map((n) =>
      `<div class="item ${esc(n.urgency)}${n.quiet ? " quiet" : ""}"><div class="row"><b class="grow">${esc(n.summary)}</b><span class="dim">${esc(n.app)}</span><button data-d="${n.id}">dismiss</button></div>` +
      (n.body ? `<div class="dim">${esc(n.body)}</div>` : "") +
      (n.actions.length ? `<div class="row">${n.actions.map(([k, label]) => `<button data-i="${n.id}" data-k="${esc(k)}">${esc(label)}</button>`).join("")}</div>` : "") + `</div>`).join("") : `<div class="empty">no notifications</div>`;
    for (const b of $("items").querySelectorAll("[data-d]")) b.onclick = () => send({ type: "dismiss", id: Number(b.dataset.d) });
    for (const b of $("items").querySelectorAll("[data-i]")) b.onclick = () => send({ type: "invoke", id: Number(b.dataset.i), action: b.dataset.k });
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
