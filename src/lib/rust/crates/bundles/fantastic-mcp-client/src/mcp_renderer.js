import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";

// AN MCP CONNECTOR'S RENDERER (`export function mount(ctx)`): its url, the server, and its tools
// (each one of this agent's verbs, with its signature). MVVM (#1100): `McpVM` holds what is shown,
// fed by the agent's plain `reflect` (one-line verb docs) and read again on its `tools_listed`;
// `render` draws it; ⟳ is the `relist` command (a `boot` on its own agent: the server lists its
// tools again).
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

/** Its own verbs, which are not the server's tools. */
export const OWN = new Set(["boot", "reflect"]);

/** What the view shows of a reflect reply `r` of agent `id`: {error}, or the connector. */
export function mcpShape(r, id) {
  if (!r || (typeof r.error === "string" && r.url === undefined)) return { error: r ? r.error : "no reply" };
  const srv = r.server && typeof r.server === "object" ? r.server : {};
  const verbs = r.verbs && typeof r.verbs === "object" && !Array.isArray(r.verbs) ? r.verbs : {};
  return {
    url: String(r.url ?? id),
    server: (String(srv.name ?? "—") + " " + String(srv.version ?? "")).trim(),
    last_error: typeof r.last_error === "string" && r.last_error !== "" ? r.last_error : null,
    instructions: typeof r.instructions === "string" && r.instructions !== "" ? r.instructions : null,
    tools: Object.entries(verbs)
      .filter(([n]) => !OWN.has(n))
      .map(([name, sig]) => ({ name, sig: typeof sig === "string" ? sig : "" })),
    skipped: (Array.isArray(r.skipped) ? r.skipped : []).map((s) => "skipped " + String(s.name) + ": " + String(s.why)),
  };
}

//   inputs     reply (the agent's last reflect, or {error})
//   outputs    shown (`mcpShape`)
//   commands   read(), relist()
//   services   agent (ctx.agent: call, reflect, on), id, page (ctx.page: onReconnect)
export class McpVM extends ViewModel {
  reply = signal(null);
  shown = computed(() => mcpShape(this.reply.value, this.id));
  #latest = 0;

  constructor({ agent, id, page = {} }) {
    super();
    this.agent = agent;
    this.id = id;
    // a listing redraws on `tools_listed`; a failed one shows on its reply (`last_error`)
    this.own(
      agent.on((ev) => {
        if (ev && ev.type === "tools_listed") this.read();
      }),
    );
    // the page's socket came back: what changed meanwhile is read
    if (typeof page.onReconnect === "function") this.own(page.onReconnect(() => void this.read()));
    this.read();
  }

  /** The agent's reflect again. Reads may overlap (an event, a reconnect, a relist): only the newest lands. */
  read() {
    const mine = ++this.#latest;
    return this.agent.reflect({ tier: "oneliners" }).then(
      (r) => {
        if (mine === this.#latest) this.#took(r);
      },
      (e) => {
        if (mine === this.#latest) this.#took({ error: String(e) });
      },
    );
  }

  /** The server lists its tools again (the agent's own `boot`), then the view reads it. */
  relist() {
    return this.agent.call({ type: "boot" }).then(
      () => this.read(),
      (e) => this.#took({ error: String(e) }),
    );
  }

  #took(r) {
    if (this.disposed) return;
    const next = r ?? null;
    // the same reply again draws nothing anew: a read on a reconnect or an event that answers
    // what is shown keeps the view, ⟳ under the pointer included
    if (JSON.stringify(next) === JSON.stringify(this.reply.peek())) return;
    this.reply.value = next;
  }
}

/** The view: `root` drawn from `vm.shown`; ⟳ calls `vm.relist`. */
export function render(root, vm) {
  const s = vm.shown.value;
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  };
  root.replaceChildren();
  if ("error" in s) {
    root.append(el("div", "err", "✕ " + s.error));
    return;
  }
  root.append(el("div", "url", s.url), el("div", "srv", s.server));
  if (s.last_error !== null) root.append(el("div", "err", "✕ " + s.last_error));
  if (s.instructions !== null) root.append(el("div", "skip", s.instructions));
  const h = el("h4", "", "TOOLS · " + s.tools.length);
  const again = el("button", "", "⟳ list again");
  again.title = "ask the server for its tools again";
  again.dataset.part = "mcp-relist";
  again.addEventListener("click", () => void vm.relist());
  h.append(again);
  root.append(h);
  for (const t of s.tools) {
    const row = el("div", "tool");
    row.dataset.part = "mcp-tool";
    row.append(el("b", "", t.name));
    if (t.sig) row.append(" — " + t.sig);
    root.append(row);
  }
  for (const line of s.skipped) root.append(el("div", "skip", line));
}

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const root = document.createElement("div");
  root.className = "mcp-view";
  root.dataset.part = "mcp-view";
  ctx.body.appendChild(root);
  const vm = new McpVM({ agent: ctx.agent, id: ctx.id, page: ctx.page });
  const off = view(root, vm, render);
  return () => {
    off();
    vm.dispose();
    style.remove();
  };
}
