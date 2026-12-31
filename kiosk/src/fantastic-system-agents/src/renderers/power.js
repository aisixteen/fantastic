// THE POWER AGENT's renderer: an ES module the canvas page mounts in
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
    #buttons { flex-wrap: wrap; border-bottom: 0; }
    .bar { height: 6px; border-radius: var(--fc-radius-pill); background: var(--fc-color-surface-well); overflow: hidden; margin: 8px 0 4px; }
    .bar > i { display: block; height: 100%; background: var(--fc-color-status-ok); }
  `;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = `
  <h2>Battery</h2>
  <div id="battery"></div>
  <h2>Power</h2>
  <div id="line" class="dim"></div>
  <div id="buttons" class="row"></div>
  <div id="err" class="err"></div>
  `;
  const $ = (id) => ctx.root.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  const VERBS = ["power_off", "reboot", "suspend", "hibernate"];
  const dur = (s) => (s > 0 ? `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min` : "");
  function draw(st) {
    if (!st) return;
    if (!st.available) {
      $("battery").innerHTML = `<div class="empty">${esc(st.why || "not available")}</div>`;
      $("line").textContent = "";
    } else if (!st.battery) {
      $("battery").innerHTML = `<div class="empty">no battery</div>`;
    } else {
      const b = st.battery;
      const left = b.state === "discharging" ? dur(b.time_to_empty_s) : b.state === "charging" ? dur(b.time_to_full_s) : "";
      $("battery").innerHTML = `<div class="row"><b class="grow">${Math.round(b.percent)}%</b><span class="dim">${esc(b.state.replace(/_/g, " "))}${left ? " · " + esc(left) : ""}</span></div>` +
        `<div class="bar"><i style="width:${Math.max(0, Math.min(100, b.percent))}%"></i></div>` +
        (b.warning === "none" || b.warning === "unknown" ? "" : `<div class="err">${esc(b.warning)}</div>`);
    }
    if (st.available) {
      $("line").textContent = [st.on_battery ? "on battery" : "on mains", st.lid_closed === null ? "" : st.lid_closed ? "lid closed" : "lid open", st.sleeping ? "sleeping" : ""].filter(Boolean).join(" · ");
    }
    $("buttons").innerHTML = VERBS.map((v) => `<button data-v="${v}"${st.available && st.can[v] === "yes" ? "" : " disabled"} title="${esc(st.can[v])}">${v.replace("_", " ")}</button>`).join("");
    for (const x of $("buttons").querySelectorAll("button")) x.onclick = async () => {
      const r = await ctx.agent.call({ type: x.dataset.v });
      $("err").textContent = r && r.error ? r.error : "";
    };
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
