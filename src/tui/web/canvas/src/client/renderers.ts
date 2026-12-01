import type { Bus, ScopedBus } from "./bus.ts";

// THE RENDERER MOUNT (canvas_spec §3-4, waves §1.5). An agent's view is its
// bundle's `renderer`: a plain ES module the page loads from the canvas's
// `renderer` reply (a Blob URL `import()`), mounted into a SHADOW ROOT on the
// frame body, so its ids and CSS never clash with the page or another frame.
//
//   export function mount(ctx) { …; return () => { /* unmount */ }; }
//
//   ctx.id                      the agent's id
//   ctx.root                    the frame body's ShadowRoot (query here)
//   ctx.body                    a <div class="view"> in ctx.root, where it draws
//   ctx.agent.call(payload)     web_call on ctx.id → Promise<data> (a refusal resolves as data)
//   ctx.agent.on(fn) -> off     fn(payload) for every event emitted on ctx.id
//   ctx.bus.post / ctx.bus.on   the page bus
//   ctx.page.terminal(ctx)      the page's xterm in ctx.root (shared WebGL atlas)
//   ctx.page.gl(ctx, fn)        fn(THREE, scene, t, onFrame, cleanup) in the page's GL host
//   ctx.page.mount(id, el)      ANOTHER agent's renderer into el (chat embed cards)
//   ctx.page.files(ctx, o?)     the file tree, its I/O through ctx.agent
//   ctx.page.preview(ctx, o?)   the previewer, its I/O through ctx.agent
//   ctx.page.skin               the current skin token block (CSS text)
//
// No renderer (or the canvas answers `source: null`): the frame shows the agent's
// name and nothing else. A `redraw` swaps the module IN PLACE: the old unmount
// runs, the new module mounts into the same body; the frame, its placement and
// the bus objects stay. `window` globals stay shared on purpose.

/** What the renderer host needs of the socket. */
export interface Calls {
  call(target: string, payload: Record<string, unknown>): Promise<unknown>;
  watch(src: string, fn: (payload: Record<string, unknown>) => void): () => void;
}

export interface AgentApi {
  call(payload: Record<string, unknown>): Promise<unknown>;
  on(fn: (payload: Record<string, unknown>) => void): () => void;
}

/** A page service's options bag (the file tree's root, a preview's path…). */
export type ServiceOptions = Record<string, unknown>;

export type Unmount = () => void;

/** The page services a renderer may use. */
export interface PageServices {
  terminal(ctx: RendererCtx): Unmount;
  gl(ctx: RendererCtx, fn: GlFn): Unmount;
  files(ctx: RendererCtx, o?: ServiceOptions): Unmount;
  preview(ctx: RendererCtx, o?: ServiceOptions): Unmount;
  readonly skin: string;
}

/** A GL renderer part: `fn(THREE, scene, t, onFrame, cleanup)`. */
export type GlFn = (three: unknown, scene: unknown, t: unknown, onFrame: (cb: (time: number) => void, opt?: { hz?: number }) => void, cleanup: Array<() => void>) => void;

export interface PageApi extends PageServices {
  mount(id: string, el: HTMLElement): Unmount;
}

export interface RendererCtx {
  readonly id: string;
  readonly root: ShadowRoot;
  readonly body: HTMLElement;
  readonly agent: AgentApi;
  readonly bus: ScopedBus;
  readonly page: PageApi;
}

export type MountFn = (ctx: RendererCtx) => Unmount | void | Promise<Unmount | void>;

/** Loads a renderer's source as a module. */
export type Loader = (source: string) => Promise<{ mount?: unknown }>;

/** The browser's loader: the source as a Blob URL, imported. */
export const blobLoader: Loader = async (source) => {
  const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  try {
    return (await import(/* @vite-ignore */ url)) as { mount?: unknown };
  } finally {
    URL.revokeObjectURL(url);
  }
};

export interface RenderersOptions {
  calls: Calls;
  bus: Bus;
  /** the opened canvas: it answers `renderer {id}` */
  canvas: string;
  services: PageServices;
  load?: Loader;
}

export interface MountOptions {
  /** the name the frame shows when the agent has no renderer */
  name: string;
  /** false: known to have none (no fetch); absent: ask the canvas */
  hasRenderer?: boolean;
}

interface Mounted {
  agent: string;
  host: HTMLElement;
  root: ShadowRoot;
  o: MountOptions;
  off: Unmount | null;
  /** every `agent.on` and embed the renderer took: ended with it */
  ears: Set<Unmount>;
  /** bumped by each (re)mount and unmount: a stale mount lets go */
  seq: number;
}

const NAME_CSS = `.name-only{display:flex;align-items:center;justify-content:center;height:100%;box-sizing:border-box;padding:12px;font:600 14px var(--fc-font-family-sans,system-ui,sans-serif);color:var(--fc-color-text-bright,inherit);opacity:.8;text-align:center;word-break:break-word}.view{position:relative;width:100%;height:100%;overflow:auto;box-sizing:border-box}`;

export class Renderers {
  private readonly o: RenderersOptions & { load: Loader };
  private readonly mounted = new Map<string, Mounted>();
  private embeds = 0;

  constructor(o: RenderersOptions) {
    this.o = { ...o, load: o.load ?? blobLoader };
  }

  /** The frames mounted now (their keys: the agent id, or an embed's own key). */
  keys(): string[] {
    return [...this.mounted.keys()];
  }

  /** Mount agent `id`'s renderer into `host`'s shadow root (made once, kept). */
  async mount(id: string, host: HTMLElement, o: MountOptions): Promise<void> {
    await this.mountAs(id, id, host, o);
  }

  private async mountAs(key: string, agent: string, host: HTMLElement, o: MountOptions): Promise<void> {
    this.unmount(key);
    const root = host.shadowRoot ?? host.attachShadow({ mode: "open" });
    const m: Mounted = { agent, host, root, o, off: null, ears: new Set(), seq: 0 };
    this.mounted.set(key, m);
    await this.draw(key, m);
  }

  /** A `redraw {id}`: every frame of agent `id` swaps its module in place. */
  async redraw(id: string): Promise<void> {
    const keys = [...this.mounted].filter(([, m]) => m.agent === id).map(([k]) => k);
    await Promise.all(keys.map((k) => this.draw(k, this.mounted.get(k)!)));
  }

  /** Take frame `key`'s renderer down; its shadow root stays on the host, empty. */
  unmount(key: string): void {
    const m = this.mounted.get(key);
    if (m === undefined) return;
    this.mounted.delete(key);
    m.seq++;
    this.release(m);
    m.root.replaceChildren();
  }

  private release(m: Mounted): void {
    const off = m.off;
    m.off = null;
    if (off !== null) {
      try {
        off();
      } catch (e) {
        console.error(`[renderer] ${m.agent}'s unmount threw:`, e);
      }
    }
    for (const ear of [...m.ears]) ear();
    m.ears.clear();
  }

  private nameOnly(m: Mounted): void {
    const style = document.createElement("style");
    style.textContent = NAME_CSS;
    const el = document.createElement("div");
    el.className = "name-only";
    el.textContent = m.o.name;
    m.root.replaceChildren(style, el);
  }

  private async draw(key: string, m: Mounted): Promise<void> {
    const my = ++m.seq;
    this.release(m);
    m.root.replaceChildren();
    if (m.o.hasRenderer === false) return this.nameOnly(m);
    const r = (await this.o.calls.call(this.o.canvas, { type: "renderer", id: m.agent })) as Record<string, unknown> | null;
    if (my !== m.seq || this.mounted.get(key) !== m) return;
    const source = r !== null && typeof r === "object" && typeof r["source"] === "string" ? (r["source"] as string) : null;
    if (r !== null && typeof r === "object" && typeof r["error"] === "string") console.error(`[renderer] ${m.agent}: ${r["error"]}`);
    if (source === null) return this.nameOnly(m);
    let mod: { mount?: unknown };
    try {
      mod = await this.o.load(source);
    } catch (e) {
      console.error(`[renderer] ${m.agent}'s module did not load:`, e);
      if (my === m.seq) this.nameOnly(m);
      return;
    }
    if (my !== m.seq || this.mounted.get(key) !== m) return;
    if (typeof mod.mount !== "function") {
      console.error(`[renderer] ${m.agent}'s module exports no mount(ctx)`);
      return this.nameOnly(m);
    }
    const style = document.createElement("style");
    style.textContent = NAME_CSS;
    const body = document.createElement("div");
    body.className = "view";
    m.root.replaceChildren(style, body);
    const ctx = this.ctxOf(m, body);
    try {
      const off = await (mod.mount as MountFn)(ctx);
      if (my !== m.seq || this.mounted.get(key) !== m) {
        if (typeof off === "function") off();
        return;
      }
      m.off = typeof off === "function" ? off : null;
    } catch (e) {
      console.error(`[renderer] ${m.agent}'s mount threw:`, e);
    }
  }

  private ctxOf(m: Mounted, body: HTMLElement): RendererCtx {
    const { calls, bus, services } = this.o;
    const agent: AgentApi = {
      call: (payload) => calls.call(m.agent, payload),
      on: (fn) => {
        const off = calls.watch(m.agent, fn);
        const ear = (): void => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
    };
    const page: PageApi = {
      terminal: (c) => services.terminal(c),
      gl: (c, fn) => services.gl(c, fn),
      files: (c, o) => services.files(c, o),
      preview: (c, o) => services.preview(c, o),
      get skin() {
        return services.skin;
      },
      // an embed ends with the frame that made it, even when its renderer forgets to
      mount: (id, el) => {
        const off = this.embed(id, el);
        const ear = (): void => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
    };
    return { id: m.agent, root: m.root, body, agent, bus: bus.scoped(m.agent), page };
  }

  /** ANOTHER agent's renderer into `el` (an embed card): its own key, its own shadow root. */
  embed(id: string, el: HTMLElement): Unmount {
    const key = `${id}#embed${++this.embeds}`;
    void this.mountAs(key, id, el, { name: id });
    return () => this.unmount(key);
  }
}
