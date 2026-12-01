// The home's renderer (`user_store.tools`, `export function mount(ctx)`): this
// fantastic's folder switch and name, the stored locations, the keys (refs and hosts,
// never values) and the saved set-ups. Everything goes through its own `web_call`:
// `list`, `register_home_folder`, `name_home_folder`, `unstore`, `unstore_others`.
const CSS = `
  .view { padding: 14px 16px; font: 13px/1.45 var(--fc-font-family-sans); color: var(--fc-color-text-primary); box-sizing: border-box; height: 100%; overflow: auto; }
  h2 { margin: 14px 0 6px; font: 600 11px var(--fc-font-family-mono); letter-spacing: .6px; text-transform: uppercase; color: var(--fc-color-text-muted); }
  h2:first-child { margin-top: 0; }
  .row { display: flex; align-items: center; gap: 8px; padding: 5px 0; border-bottom: 1px solid var(--fc-color-line-faint); min-width: 0; }
  .grow { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dim { color: var(--fc-color-text-subtle); font-size: 11px; }
  code { font: 12px var(--fc-font-family-mono); }
  button { font: inherit; font-size: 12px; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 3px 10px; cursor: pointer; }
  button:hover { background: var(--fc-color-surface-hover); border-color: var(--fc-color-line-strong); }
  button.x { padding: 1px 8px; }
  .here { color: var(--fc-color-status-ok); font-size: 11px; }
  .empty { color: var(--fc-color-text-faint); padding: 4px 0; }
  .err { color: var(--fc-color-status-error); }
  label.sw { display: flex; align-items: center; gap: 6px; cursor: pointer; white-space: nowrap; }
  label.sw input { margin: 0; accent-color: var(--fc-color-accent-base); }
  input.name { flex: 1 1 auto; min-width: 0; font: 12px var(--fc-font-family-mono); color: inherit; background: var(--fc-color-surface-field); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 3px 7px; }
  a { color: var(--fc-color-accent-base); }
`;

const BODY = `
<h2>This fantastic</h2>
<div id="here" class="row"></div>
<div class="row"><input id="name" class="name" spellcheck="false"><button id="rename">name folder</button></div>
<div id="folder" class="dim"></div>
<h2>Stored locations</h2>
<div id="locs"></div>
<div style="margin-top:8px"><button id="others">unstore all others</button></div>
<h2>Keys</h2>
<div id="keys"></div>
<h2>AI set-ups</h2>
<div id="tpls"></div>
<div id="home" class="dim" style="margin-top:12px"></div>
<div id="err" class="err"></div>
`;

const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const ago = (t) => {
  if (!t) return "";
  const s = Math.max(0, Date.now() / 1000 - t);
  return s < 90 ? "just now" : s < 5400 ? `${Math.round(s / 60)} min ago` : s < 129600 ? `${Math.round(s / 3600)} h ago` : `${Math.round(s / 86400)} d ago`;
};

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = BODY;
  const $ = (id) => ctx.body.querySelector(`#${id}`);
  // typing is typing: no canvas shortcut may take a key
  const stop = (e) => e.stopPropagation();
  ctx.body.addEventListener("keydown", stop);
  let gone = false;
  async function call(type, extra) {
    const r = await ctx.agent.call(Object.assign({ type }, extra || {}));
    if (!gone) $("err").textContent = r && r.error ? r.error : "";
    return r;
  }
  async function render() {
    const r = await call("list");
    if (gone || !r || r.error) return;
    $("here").innerHTML =
      `<span class="grow"><code>${esc(r.here.path)}</code></span>` +
      `<label class="sw" title="a folder in the home's fantastics, written again on every start"><input type="checkbox" id="reg"${r.here.register_home_folder ? " checked" : ""}>register in home</label>`;
    $("reg").onchange = async (e) => {
      await call("register_home_folder", { value: e.target.checked });
      render();
    };
    $("name").value = r.here.name || "";
    $("name").placeholder = r.here.guid || "";
    $("folder").textContent = r.here.stored ? `folder: fantastics/${r.here.folder}` : "not registered";
    $("locs").innerHTML =
      r.locations.length === 0
        ? `<div class="empty">none stored</div>`
        : r.locations
            .map(
              (l, i) =>
                `<div class="row"><span class="grow"><b>${esc(l.folder)}</b> ${l.here ? '<span class="here">· this one</span>' : ""}<br><code class="dim">${esc(l.path)}</code>${l.exists ? "" : ' <span class="err">· gone</span>'}` +
                `${l.canvas ? `<br><a href="${esc(l.canvas)}" target="_blank" rel="noopener">canvas</a>` : ""}</span>` +
                `<span class="dim">${esc(ago(l.last_seen))}</span>${l.here ? "" : `<button class="x" data-i="${i}" title="unstore">×</button>`}</div>`,
            )
            .join("");
    for (const x of $("locs").querySelectorAll("button[data-i]"))
      x.onclick = async () => {
        await call("unstore", { guid: r.locations[+x.dataset.i].guid });
        render();
      };
    $("others").disabled = !r.locations.some((l) => !l.here);
    $("keys").innerHTML =
      r.keys.length === 0 ? `<div class="empty">none stored</div>` : r.keys.map((k) => `<div class="row"><code class="grow">${esc(k.ref)}</code><span class="dim">${esc(k.host)}</span></div>`).join("");
    $("tpls").innerHTML = r.saved.length === 0 ? `<div class="empty">none saved</div>` : r.saved.map((t) => `<div class="row"><code class="grow">${esc(t)}</code></div>`).join("");
    $("home").textContent = `kept in ${r.home}`;
  }
  $("others").onclick = async () => {
    await call("unstore_others");
    render();
  };
  $("rename").onclick = async () => {
    await call("name_home_folder", { name: $("name").value.trim() || null });
    render();
  };
  render();
  return () => {
    gone = true;
    ctx.body.removeEventListener("keydown", stop);
    style.remove();
  };
}
