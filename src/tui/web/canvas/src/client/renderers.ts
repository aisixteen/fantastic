import type { Bus, ScopedBus } from "./bus.ts";

// THE RENDERER MOUNT. An agent's view is its
// bundle's `renderer`: a plain ES module the page loads from the kernel's
// `renderer` reply (a Blob URL `import()`), mounted into a SHADOW ROOT on the
// frame body, so its ids and CSS never clash with the page or another frame.
//
//   export function mount(ctx) { …; return () => { /* unmount */ }; }
//
//   ctx.id                      the agent's id
//   ctx.root                    the frame body's ShadowRoot (query here)
//   ctx.body                    a <div class="view"> in ctx.root, where it draws
//   ctx.reflect                 the agent's reflect, read by the page (the kernel's plain
//                               `reflect`) before mount
//   ctx.fit({max_width?})       sizes the frame to what the body draws: the page measures
//                               the body and asks the canvas (its `move`) for that
//                               w/h → Promise<{width, height, overflowed}>
//   ctx.agent.call(payload)     ctx.id's own verb payload.type → Promise<data> (a refusal resolves as data)
//   ctx.agent.reflect(flags?)   the agent's reflect again (a fresh read)
//   ctx.agent.on(fn) -> off     fn(payload) for every event emitted on ctx.id
//   ctx.bus.post / ctx.bus.on   the page bus
//   ctx.page.terminal(ctx)      the page's xterm in ctx.root (shared WebGL atlas)
//   ctx.page.gl(ctx, part)      a part in the page's ONE shared GL scene: `part` is a gl
//                               source (text) or fn(THREE, scene, t, onFrame, cleanup);
//                               a GL cell is a py_agent whose renderer runs its gl here
//   ctx.page.mount(id, el, o?)  ANOTHER agent's renderer into el (chat embed cards, a host's
//                               panes; an agent already up the chain, or a card past
//                               EMBED_DEPTH, shows why instead). `o.open` makes this frame
//                               the MOUNTER of it: the opens of that renderer (and of what
//                               it mounts, when those mount with no `open`) come to
//                               `o.open(target)`
//   ctx.page.open(target)       ask to OPEN an agent (`id`) or a path (`{path}`): it goes to
//                               the mounter that mounted this frame; with none, to the next
//                               mounter up; with none, to the page host (`RenderersOptions.open`)
//   ctx.page.dock(ctx)          a view group's layout (ctx.reflect.layout, then each `layout`
//                               event of ctx.agent) drawn as tabs and splits, each leaf another
//                               agent's own view; its edits go through ctx.agent (`layout`)
//   ctx.page.files(ctx, o?)     the file tree, its I/O through ctx.agent
//   ctx.page.preview(ctx, o?)   the previewer, its I/O through ctx.agent
//   ctx.page.skin               the current skin token block (CSS text)
//   ctx.page.answer(person, re, answer)  the person's answer to question `re`, sent by
//                               the page's leg to `person` (`answer_inquiry`, its own line)
//   ctx.page.jobs(id)           exec agent `id`'s job table: the page's leg's `status` on it
//                               (its own line) → Promise<data>
//   ctx.page.schedules(id)      scheduler `id`'s schedules: the page's leg's `list` on it
//                               (its own line) → Promise<data>
//   ctx.page.watch(id, fn) -> off  fn(payload) for every event emitted on agent `id` (the
//                               page's leg's `watch`, its own line); ends with the frame
//   ctx.page.onReconnect(fn) -> off  fn() when the page's socket came back or the server dropped
//                               live events: the renderer reads what it shows again; ends with the frame
//   ctx.page.keep(make) -> value  the page's one value for this frame's agent (a view-model): `make()`
//                               the first time, the same one after the frame went and mounts again; an
//                               embed card's is made anew each time
//
// No renderer (or the kernel answers `source: null`): the frame shows the agent's
// name and nothing else. A `redraw` swaps the module IN PLACE: the old unmount
// runs, the new module mounts into the same body; the frame, its placement and
// the bus objects stay. `window` globals stay shared on purpose.

/** What the renderer host needs of the socket. */
export interface Calls {
  call(target: string, payload: Record<string, unknown>): Promise<unknown>;
  /** the kernel's plain `reflect` of `target` */
  reflect(target: string, args?: Record<string, unknown>): Promise<unknown>;
  watch(src: string, fn: (payload: Record<string, unknown>) => void): () => void;
  /** the person's answer to question `re`: `answer_inquiry` on `person` */
  answer(person: string, re: number, answer: unknown): Promise<unknown>;
  /** exec agent `target`'s job table: `status` on it */
  status(target: string): Promise<unknown>;
  /** scheduler `target`'s schedules: `list` on it */
  schedules(target: string): Promise<unknown>;
}

export interface AgentApi {
  call(payload: Record<string, unknown>): Promise<unknown>;
  reflect(args?: Record<string, unknown>): Promise<unknown>;
  on(fn: (payload: Record<string, unknown>) => void): () => void;
  /** true once the agent itself is gone (its frame was removed as the canvas dropped it):
   *  a dispose then has nothing to tell it, and the kernel dropped its watches with it */
  gone?(): boolean;
}

/** A page service's options bag (the file tree's root, a preview's path…). */
export type ServiceOptions = Record<string, unknown>;

export type Unmount = () => void;

/** The page services a renderer may use. */
export interface PageServices {
  terminal(ctx: RendererCtx): Unmount;
  dock(ctx: RendererCtx): Unmount;
  gl(ctx: RendererCtx, part: GlFn | string): Unmount;
  files(ctx: RendererCtx, o?: ServiceOptions): Unmount;
  preview(ctx: RendererCtx, o?: ServiceOptions): Unmount;
  /** `fn` runs when the page's socket reopened or the server dropped live events */
  onReconnect(fn: () => void): Unmount;
  readonly skin: string;
}

/** A GL renderer part: `fn(THREE, scene, t, onFrame, cleanup)`. */
export type GlFn = (three: unknown, scene: unknown, t: unknown, onFrame: (cb: (time: number) => void, opt?: { hz?: number }) => void, cleanup: Array<() => void>) => void;

/** What a renderer asks to open: an agent's id, or a path. */
export type OpenTarget = string | { path: string };

/** Takes an open: a mounter's (`ctx.page.mount(id, el, {open})`) or the page host's. */
export type OpenFn = (target: OpenTarget) => void;

/** What a mounter says of the renderer it mounts. */
export interface EmbedOptions {
  /** the mounter takes the opens of the mounted renderer */
  open?: OpenFn;
}

export interface PageApi extends PageServices {
  mount(id: string, el: HTMLElement, o?: EmbedOptions): Unmount;
  open(target: OpenTarget): void;
  /** the person's answer to question `re`, sent by the page's leg to `person` */
  answer(person: string, re: number, answer: unknown): Promise<unknown>;
  /** exec agent `id`'s job table, read by the page's leg (`status`) */
  jobs(id: string): Promise<unknown>;
  /** scheduler `id`'s schedules, read by the page's leg (`list`) */
  schedules(id: string): Promise<unknown>;
  /** every event emitted on agent `id`, heard by the page's leg, until the returned off or the frame's end */
  watch(id: string, fn: (payload: Record<string, unknown>) => void): () => void;
  /** the page's one value for this frame's agent: `make()` the first time, the same after the frame
   *  is gone and mounted again (a view-model); an embed card's is made anew each time */
  keep<T>(make: () => T): T;
}

/** What `ctx.fit` measured (and asked the canvas for). */
export interface Fit {
  width: number;
  height: number;
  /** the body still overflows at that size (content wider than `max_width` cannot wrap) */
  overflowed: boolean;
  /** the canvas refused the resize: its answer */
  refusal?: unknown;
}

export interface FitOptions {
  max_width?: number;
}

export interface RendererCtx {
  readonly id: string;
  readonly root: ShadowRoot;
  readonly body: HTMLElement;
  readonly reflect: unknown;
  fit(o?: FitOptions): Promise<Fit>;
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
  /** the opened canvas: a fitted frame's `move` goes to it */
  canvas: string;
  services: PageServices;
  load?: Loader;
  /** the page host: takes an open no mounter took (absent: such an open throws) */
  open?: OpenFn;
  /** where the canvas holds frame `id` now (its x/y): `ctx.fit` keeps it there. None
   *  (a page with no placement): `ctx.fit` measures and asks nothing. */
  placeOf?: (id: string) => { x: number; y: number } | null;
}

/** The body's natural size: as wide as it draws (at most `maxWidth`, wrapping there),
 *  as tall as that width makes it; and whether it still overflows that box. Layout
 *  pixels (the canvas zoom is a transform and does not count). The body's own style
 *  is put back as it was. */
export function measure(body: HTMLElement, maxWidth?: number): Pick<Fit, "width" | "height" | "overflowed"> {
  const s = body.style;
  const was = { width: s.width, height: s.height, overflow: s.overflow };
  try {
    s.overflow = "visible";
    s.height = "auto";
    s.width = "max-content";
    const natural = Math.ceil(body.offsetWidth);
    const width = typeof maxWidth === "number" && maxWidth > 0 ? Math.min(natural, Math.floor(maxWidth)) : natural;
    s.width = `${width}px`;
    const height = Math.ceil(body.offsetHeight);
    s.height = `${height}px`;
    s.overflow = was.overflow;
    const overflowed = body.scrollWidth > body.clientWidth + 1 || body.scrollHeight > body.clientHeight + 1;
    return { width, height, overflowed };
  } finally {
    s.width = was.width;
    s.height = was.height;
    s.overflow = was.overflow;
  }
}

/** The kernel's root: it answers `renderer {id}` (the leg's line on `id` judges it). */
export const KERNEL = "kernel";

const refusalOf = (r: unknown): boolean => r !== null && typeof r === "object" && typeof (r as Record<string, unknown>)["error"] === "string";

export interface MountOptions {
  /** the name the frame shows when the agent has no renderer */
  name: string;
  /** false: known to have none (no fetch); absent: ask the kernel */
  hasRenderer?: boolean;
}

interface Mounted {
  /** the frame's key: the agent id, or an embed's own */
  key: string;
  agent: string;
  host: HTMLElement;
  root: ShadowRoot;
  o: MountOptions;
  off: Unmount | null;
  /** every `agent.on` and embed the renderer took: ended with it */
  ears: Set<Unmount>;
  /** bumped by each (re)mount and unmount: a stale mount lets go */
  seq: number;
  /** the agent is gone: unmounted because the canvas dropped it */
  gone: boolean;
  /** the mount that made this one (an embed), and the mounter's `open`; none for a frame
   *  the page itself mounted */
  from: { frame: Mounted; open?: OpenFn } | null;
}

/** How deep cards may nest under the frame the page mounted: a card, a card in that card, and
 *  so on (#515). */
export const EMBED_DEPTH = 3;

/** Why an embed of `id` is refused, under the frames `above` (its mounter first, that one's
 *  mounter next, up to the frame the page mounted): a LOOP (`id` is already shown up the
 *  chain: A embeds B embeds A) or past the depth cap. Null: it may mount. */
export function embedRefusal(above: readonly string[], id: string): string | null {
  if (above.includes(id)) return `${id} is already shown above this card (an embed loop)`;
  if (above.length > EMBED_DEPTH) return `${id}: cards nest at most ${EMBED_DEPTH} deep`;
  return null;
}

const NAME_CSS = `.name-only:has(+ .refused-why){height:auto;padding-top:24px}.refused-why{padding:0 12px 12px;font:12px var(--fc-font-family-sans,system-ui,sans-serif);color:var(--fc-color-text-muted,inherit);text-align:center;word-break:break-word}.name-only{display:flex;align-items:center;justify-content:center;height:100%;box-sizing:border-box;padding:12px;font:600 14px var(--fc-font-family-sans,system-ui,sans-serif);color:var(--fc-color-text-bright,inherit);opacity:.8;text-align:center;word-break:break-word}.view{position:relative;width:100%;height:100%;overflow:auto;box-sizing:border-box}`;

export class Renderers {
  private readonly o: RenderersOptions & { load: Loader };
  private readonly mounted = new Map<string, Mounted>();
  /** the values `ctx.page.keep` holds, by agent id: they outlive the frames that made them */
  private readonly kept = new Map<string, unknown>();
  private embeds = 0;

  constructor(o: RenderersOptions) {
    this.o = { ...o, load: o.load ?? blobLoader };
  }

  /** The frames mounted now (their keys: the agent id, or an embed's own key). */
  keys(): string[] {
    return [...this.mounted.keys()];
  }

  /** Mount agent `id`'s renderer into `host`'s shadow root (made once, kept). */
  async mount(id: string, host: HTMLElement, o: MountOptions, key: string = id): Promise<void> {
    await this.mountAs(key, id, host, o);
  }

  private async mountAs(key: string, agent: string, host: HTMLElement, o: MountOptions, from: Mounted["from"] = null): Promise<void> {
    this.unmount(key);
    const root = host.shadowRoot ?? host.attachShadow({ mode: "open" });
    const m: Mounted = { key, agent, host, root, o, off: null, ears: new Set(), seq: 0, gone: false, from };
    this.mounted.set(key, m);
    await this.draw(key, m);
  }

  /** A `redraw {id}`: every frame of agent `id` swaps its module in place. */
  async redraw(id: string): Promise<void> {
    const keys = [...this.mounted].filter(([, m]) => m.agent === id).map(([k]) => k);
    await Promise.all(keys.map((k) => this.draw(k, this.mounted.get(k)!)));
  }

  /** Take frame `key`'s renderer down; its shadow root stays on the host, empty. */
  unmount(key: string, gone = false): void {
    const m = this.mounted.get(key);
    if (m === undefined) return;
    m.gone = gone;
    if (gone && key === m.agent) this.kept.delete(m.agent);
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

  /** The agent's name, and why it shows no view when its renderer was refused (`why`): a
   *  canvas cell and an embed card both draw here, so both say the same reason (#515). */
  private nameOnly(m: Mounted, why = ""): void {
    const style = document.createElement("style");
    style.textContent = NAME_CSS;
    const el = document.createElement("div");
    el.className = "name-only";
    el.textContent = m.o.name;
    if (why === "") return m.root.replaceChildren(style, el);
    const reason = document.createElement("div");
    reason.className = "refused-why";
    reason.textContent = why;
    m.root.replaceChildren(style, el, reason);
  }

  private async draw(key: string, m: Mounted): Promise<void> {
    const my = ++m.seq;
    this.release(m);
    m.root.replaceChildren();
    if (m.o.hasRenderer === false) return this.nameOnly(m);
    const r = (await this.o.calls.call(KERNEL, { type: "renderer", id: m.agent })) as Record<string, unknown> | null;
    if (my !== m.seq || this.mounted.get(key) !== m) return;
    const source = r !== null && typeof r === "object" && typeof r["source"] === "string" ? (r["source"] as string) : null;
    const why = r !== null && typeof r === "object" && typeof r["error"] === "string" ? (r["error"] as string) : "";
    if (why !== "") console.error(`[renderer] ${m.agent}: ${why}`);
    if (source === null) return this.nameOnly(m, why);
    // the agent's reflect (the kernel's own read) comes with the module: handed in as ctx.reflect
    const reflected = this.o.calls.reflect(m.agent);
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
    const reflect = await reflected;
    if (my !== m.seq || this.mounted.get(key) !== m) return;
    const ctx = this.ctxOf(m, body, reflect);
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

  private ctxOf(m: Mounted, body: HTMLElement, reflect: unknown): RendererCtx {
    const { calls, bus, services, canvas, placeOf } = this.o;
    const agent: AgentApi = {
      call: (payload) => calls.call(m.agent, payload),
      reflect: (args) => calls.reflect(m.agent, args),
      gone: () => m.gone,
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
      gl: (c, part) => services.gl(c, part),
      dock: (c) => services.dock(c),
      files: (c, o) => services.files(c, o),
      preview: (c, o) => services.preview(c, o),
      onReconnect: (fn) => {
        const off = services.onReconnect(fn);
        const ear = (): void => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
      keep: <T>(make: () => T): T => {
        if (m.key !== m.agent) return make();
        if (!this.kept.has(m.agent)) this.kept.set(m.agent, make());
        return this.kept.get(m.agent) as T;
      },
      get skin() {
        return services.skin;
      },
      open: (target) => this.open(m, target),
      answer: (person, re, answer) => calls.answer(person, re, answer),
      jobs: (id) => calls.status(id),
      schedules: (id) => calls.schedules(id),
      // a watch ends with the frame that made it, even when its renderer forgets to
      watch: (id, fn) => {
        const off = calls.watch(id, fn);
        const ear = (): void => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
      // an embed ends with the frame that made it, even when its renderer forgets to
      mount: (id, el, eo) => {
        const off = this.embed(id, el, { frame: m, ...(eo?.open !== undefined ? { open: eo.open } : {}) });
        const ear = (): void => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
    };
    // FIT: only a frame of its own moves (an embed card measures, the canvas keeps its host)
    const fit = async (o: FitOptions = {}): Promise<Fit> => {
      const got: Fit = measure(body, o.max_width);
      const at = m.key === m.agent && placeOf !== undefined ? placeOf(m.agent) : null;
      if (at === null) return got;
      const r = await calls.call(canvas, { type: "move", id: m.agent, x: Math.round(at.x), y: Math.round(at.y), w: got.width, h: got.height });
      if (refusalOf(r)) got.refusal = r;
      return got;
    };
    return { id: m.agent, root: m.root, body, reflect, fit, agent, bus: bus.scoped(m.agent), page };
  }

  /** ANOTHER agent's renderer into `el` (an embed card): its own key, its own shadow root.
   *  `from` is the mount that makes it, and the mounter's `open` if it takes the opens. */
  embed(id: string, el: HTMLElement, from: Mounted["from"] = null): Unmount {
    const key = `${id}#embed${++this.embeds}`;
    const above: string[] = [];
    for (let link = from; link !== null; link = link.frame.from) above.push(link.frame.agent);
    // a loop or past the cap: the card shows why, and its renderer is never asked for
    const refused = embedRefusal(above, id);
    if (refused !== null) console.error(`[renderer] ${refused}`);
    void this.mountAs(key, id, el, refused === null ? { name: id } : { name: refused, hasRenderer: false }, from);
    return () => this.unmount(key);
  }

  /** `ctx.page.open` of frame `m`: the mounter that mounted it takes it; a mount with no
   *  `open` passes it to the mounter above; past the last mounter, the page host. */
  private open(m: Mounted, target: OpenTarget): void {
    const ok = typeof target === "string" ? target !== "" : target !== null && typeof target === "object" && typeof target.path === "string" && target.path !== "";
    if (!ok) throw new TypeError("ctx.page.open: an agent id, or {path}");
    for (let link = m.from; link !== null; link = link.frame.from) {
      if (link.open !== undefined) return link.open(target);
    }
    const host = this.o.open;
    if (host === undefined) throw new Error(`ctx.page.open: no mounter took it, and this page host opens nothing`);
    host(target);
  }
}
