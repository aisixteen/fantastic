// THE NETWORK AGENT's renderer: an ES module the canvas page mounts in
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
    code { font: 12px var(--fc-font-family-mono); }
    button { font: inherit; font-size: 12px; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 11px; cursor: pointer; }
    button:hover:not(:disabled) { color: var(--fc-color-text-bright); border-color: var(--fc-color-line-strong); }
    button:disabled { opacity: .45; cursor: default; }
    input { font: inherit; font-size: 12px; color: inherit; background: var(--fc-color-surface-field); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 8px; min-width: 0; }
    input::placeholder { color: var(--fc-color-text-muted); opacity: 1; }
    :focus-visible { outline: 2px solid var(--fc-color-accent-base); outline-offset: 1px; }
    .empty { color: var(--fc-color-text-muted); padding: 4px 0; }
    .err { color: var(--fc-color-status-error-text); }
    .bar { width: 38px; height: 6px; border-radius: var(--fc-radius-pill); background: var(--fc-color-surface-well); overflow: hidden; flex: none; }
    .bar > i { display: block; height: 100%; background: var(--fc-color-status-ok); }
  `;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = `
  <h2>Network</h2>
  <div id="line" class="row"></div>
  <div id="devices"></div>
  <h2>Wi-Fi</h2>
  <div id="aps"></div>
  <h2>Saved</h2>
  <div id="known"></div>
  <div id="err" class="err"></div>
  `;
  const $ = (id) => ctx.root.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  const say = (r) => { $("err").textContent = r && r.error ? r.error : ""; };
  // an intent, then the reply's refusal (if any) is shown; the state comes by event
  const send = async (msg) => say(await ctx.agent.call(msg));
  let held = null;
  // a redraw would wipe a password being typed: wait for the box to lose focus
  function draw(st) {
    if (!st) return;
    if (ctx.root.activeElement && ctx.root.activeElement.tagName === "INPUT") { held = st; return; }
    held = null;
    if (!st.available) {
      $("line").innerHTML = `<span class="empty">${esc(st.why || "not available")}</span>`;
      for (const k of ["devices", "aps", "known"]) $(k).innerHTML = "";
      return;
    }
    $("line").innerHTML = `<b class="grow">${esc(st.state.replace(/_/g, " "))}</b><span class="dim">${esc(st.connectivity)}</span>` +
      `<button data-w="${st.wireless.enabled ? 0 : 1}"${st.wireless.hardware_enabled ? "" : " disabled"}>wi-fi ${st.wireless.enabled ? "off" : "on"}</button>`;
    $("line").querySelector("button").onclick = (e) => send({ type: "set_wireless", enabled: e.target.dataset.w === "1" });
    $("devices").innerHTML = st.devices.length ? st.devices.map((d) =>
      `<div class="row"><code>${esc(d.iface)}</code><span class="grow">${esc(d.connection || d.state)}</span><span class="dim">${esc(d.ip4.join(" "))}</span>` +
      (d.connection ? `<button data-off="${esc(d.iface)}">disconnect</button>` : "") + `</div>`).join("") : `<div class="empty">no devices</div>`;
    for (const b of $("devices").querySelectorAll("[data-off]")) b.onclick = () => send({ type: "deactivate", iface: b.dataset.off });
    $("aps").innerHTML = `<div class="row"><button id="scan">scan</button></div>` + (st.access_points.length ? st.access_points.map((a, i) =>
      `<div class="row"><span class="grow">${esc(a.ssid)}${a.active ? " ·" : ""}</span><span class="dim">${esc(a.security)}</span><span class="bar"><i style="width:${a.strength}%"></i></span>` +
      (a.active ? "" : `<input type="password" placeholder="password" data-pw="${i}"${a.security === "open" || a.known ? " hidden" : ""} size="10"><button data-c="${i}">connect</button>`) + `</div>`).join("") : `<div class="empty">no networks</div>`);
    $("scan").onclick = () => send({ type: "scan" });
    for (const b of $("aps").querySelectorAll("[data-c]")) b.onclick = () => {
      const i = Number(b.dataset.c), box = $("aps").querySelector(`[data-pw="${i}"]`);
      const msg = { type: "connect", ssid: st.access_points[i].ssid };
      if (box && box.value) msg.password = box.value;
      // the password leaves the page with the intent
      if (box) box.value = "";
      send(msg);
    };
    $("known").innerHTML = st.known.length ? st.known.map((k) =>
      `<div class="row"><span class="grow">${esc(k.id)}</span><span class="dim">${esc(k.kind)}</span><button data-up="${esc(k.uuid)}">connect</button><button data-fg="${esc(k.uuid)}">forget</button></div>`).join("") : `<div class="empty">none</div>`;
    for (const b of $("known").querySelectorAll("[data-up]")) b.onclick = () => send({ type: "activate", uuid: b.dataset.up });
    for (const b of $("known").querySelectorAll("[data-fg]")) b.onclick = () => send({ type: "forget", uuid: b.dataset.fg });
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
