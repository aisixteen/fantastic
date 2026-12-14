// An MCP connector's renderer (`export function mount(ctx)`): its url, the server, and
// its tools (each one of this agent's verbs, with its signature), live on its
// `tools_listed`. It reads the page's plain `reflect` of the agent (one-line verb docs).
// ⟳ is a `web_call` `boot` on its own agent: it lists the server's tools again.
const CSS = `
.mcp-view { padding: 12px 16px; height: 100%; overflow: auto; box-sizing: border-box;
  font: 12px/1.5 var(--fc-font-family-mono); color: var(--fc-color-text-cool); }
.mcp-view .url { color: var(--fc-color-text-bright); font-size: 13px; word-break: break-all; }
.mcp-view .srv { color: var(--fc-color-accent-base); margin: 2px 0 8px; }
.mcp-view .err { color: var(--fc-color-status-error); margin: 4px 0; white-space: pre-wrap; }
.mcp-view .skip { color: color-mix(in srgb, var(--fc-color-text-cool) 45%, transparent); }
.mcp-view h4 { margin: 10px 0 4px; font-size: 11px; letter-spacing: .1em; display: flex; justify-content: space-between;
  color: color-mix(in srgb, var(--fc-color-text-cool) 50%, transparent); }
.mcp-view h4 button { background: transparent; border: 1px solid color-mix(in srgb, var(--fc-color-accent-base) 40%, transparent);
  color: var(--fc-color-accent-base); border-radius: var(--fc-radius-control); font: inherit; cursor: pointer; padding: 0 6px; }
.mcp-view .tool { margin: 3px 0; }
.mcp-view .tool b { color: var(--fc-color-status-ok); font-weight: 600; }
`;

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const root = document.createElement("div");
  root.className = "mcp-view";
  root.dataset.part = "mcp-view";
  ctx.body.appendChild(root);
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  };
  let gone = false;
  // its own verbs are not the server's tools
  const OWN = new Set(["boot", "reflect", "web_call"]);
  const draw = (r) => {
    if (gone) return;
    root.replaceChildren();
    if (!r || (typeof r.error === "string" && r.url === undefined)) {
      root.append(el("div", "err", "✕ " + (r ? r.error : "no reply")));
      return;
    }
    root.append(el("div", "url", String(r.url ?? ctx.id)));
    const srv = r.server && typeof r.server === "object" ? r.server : {};
    root.append(el("div", "srv", (String(srv.name ?? "—") + " " + String(srv.version ?? "")).trim()));
    if (typeof r.last_error === "string" && r.last_error !== "") root.append(el("div", "err", "✕ " + r.last_error));
    if (typeof r.instructions === "string" && r.instructions !== "") root.append(el("div", "skip", r.instructions));
    const verbs = r.verbs && typeof r.verbs === "object" && !Array.isArray(r.verbs) ? r.verbs : {};
    const tools = Object.entries(verbs).filter(([n]) => !OWN.has(n));
    const h = el("h4", "", "TOOLS · " + tools.length);
    const again = el("button", "", "⟳ list again");
    again.title = "ask the server for its tools again";
    again.dataset.part = "mcp-relist";
    again.addEventListener("click", relist);
    h.append(again);
    root.append(h);
    for (const [name, sig] of tools) {
      const row = el("div", "tool");
      row.dataset.part = "mcp-tool";
      row.append(el("b", "", name));
      if (typeof sig === "string" && sig) row.append(" — " + sig);
      root.append(row);
    }
    for (const s of Array.isArray(r.skipped) ? r.skipped : []) root.append(el("div", "skip", "skipped " + String(s.name) + ": " + String(s.why)));
  };
  const redraw = () => ctx.agent.reflect({ tier: "oneliners" }).then(draw, (e) => draw({ error: String(e) }));
  // its own list step; a listing redraws on `tools_listed`, a failure on its reply (`last_error`)
  const relist = () => ctx.agent.call({ type: "boot" }).then(redraw, (e) => draw({ error: String(e) }));
  redraw();
  const off = ctx.agent.on((ev) => {
    if (ev && ev.type === "tools_listed") redraw();
  });
  return () => {
    gone = true;
    off();
    style.remove();
  };
}
