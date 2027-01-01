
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
//   ctx.agent.update(fields)    the agent's own record: the kernel's `update_agent` with these fields, judged by the
//                               page's leg's line on the agent (`update`) → Promise<data> (a refusal resolves as data)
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
//                               mounter up; with none, to the page host (`RenderersOptions.open`).
//                               A path is a project path as `ctx.page.stat` answered it; with it
//                               `dir: true` (a folder: shown in the page's file list), `among`
//                               (the files it is one of: the opened file's previous and next) and
//                               `line` (from 1: the line of a text file its preview shows)
//   ctx.page.stat(paths)        is each path there, as the page's own file list names it (#1374):
//                               → Promise<[{path, size, dir, picture} | null]>, one per path
//                               given; `path` is the project path, `picture` a picture small
//                               enough for `ctx.page.picture`. A full path outside the list's
//                               folder, a path the list does not name, and every path on a page
//                               with no file list are null. No file is read
//   ctx.page.picture(path)      the picture file at a project path, read whole as the preview
//                               reads one (#1374): → Promise<{url, free()} | null>; `url` is an
//                               object URL, `free()` lets the bytes go (call it when the picture
//                               leaves). Null: no picture, too large, not read, or no canvas page
//   ctx.page.face(id)           agent `id`'s picture as the page's short agents list draws it (#1312): its markup,
//                               for a chat `{robot}`, the colour of its robot (`@fantastic/robot/stand.js` draws it);
//                               null (a page with no list, an agent that list has no row for); undefined while
//                               it is not known yet (the host waits for its list, `Renderers.awaitList`, or the
//                               list has not read its rows). Read inside an effect it is read again when the
//                               answer changes
//   ctx.page.faces(of) -> off   the agents list's: `of(id)` answers `ctx.page.face` while this frame is mounted
//   ctx.page.dock(ctx)          a view group's layout (ctx.reflect.layout, then each `layout`
//                               event of ctx.agent) drawn as tabs and splits, each leaf another
//                               agent's own view; its edits go through ctx.agent (`layout`)
//   ctx.page.files(ctx, o?)     the file tree, its I/O through ctx.agent
//   ctx.page.preview(ctx, o?)   the previewer, its I/O through ctx.agent
//   ctx.page.skin               the current skin token block (CSS text)
//   ctx.page.jobs(id, jobId?)   exec agent `id`'s job table: the page's leg's `status` on it
//                               (its own line), with `jobId` that job's full row → Promise<data>
//   ctx.page.monitors(id)       exec agent `id`'s monitors: the page's leg's `monitors` on it
//                               (its own line) → Promise<data>
//   ctx.page.schedules(id)      scheduler `id`'s schedules: the page's leg's `list` on it
//                               (its own line) → Promise<data>
//   ctx.page.canvases()         the canvases of the kernel: the page's leg's `canvases` on the canvas it opened
//                               (its own line) → Promise<data>
//   ctx.page.head({state, label, chat, robot, mood, since, next})  what the head over this view says of its agent (#1366): `label` a
//                               few words, `state` asks | working | done | failed | "" (nothing to mark), `chat`: it is
//                               a chat, whose picture is its robot: `robot` its colour, `mood` how it does. A page
//                               with a head of its own over the view (its host has `data-host-head`) draws it.
//                               `since`: when its oldest open question was asked; `next()` goes to its next one,
//                               false past the last (the page's key for the next question, #1260)
//   ctx.page.watch(id, fn) -> off  fn(payload) for every event emitted on agent `id` (the
//                               page's leg's `watch`, its own line); ends with the frame
//   ctx.page.onReconnect(fn) -> off  fn() when the page's socket came back or the server dropped
//                               live events: the renderer reads what it shows again; ends with the frame
//   ctx.page.keep(make) -> value  the page's one value for this frame's agent (the VM keep-alive): `make()`
//                               the first time, the same one after the frame went and mounts again; an
//                               embed card's is made anew each time
//
// No renderer (or the kernel answers `source: null`): the frame shows the agent's
// name and nothing else. A `redraw` swaps the module IN PLACE: the old unmount
// runs, the new module mounts into the same body; the frame, its placement and
// the bus objects stay. `window` globals stay shared on purpose.
//
// AN AGENT OPENED AGAIN is drawn from the module it had, with no wait for it; the kernel is asked
// for its renderer a little later, and a view whose module is another one by then swaps in place.

import { readAgain } from "./ws.js";
import { signal } from "./vm.js";

/** The browser's loader: the source as a Blob URL, imported. */
export const blobLoader = async (source) => {
  const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  try {
    return (await import(/* @vite-ignore */ url));
  } finally {
    URL.revokeObjectURL(url);
  }
};

/** The body's natural size: as wide as it draws (at most `maxWidth`, wrapping there),
 *  as tall as that width makes it; and whether it still overflows that box. Layout
 *  pixels (the canvas zoom is a transform and does not count). The body's own style
 *  is put back as it was. */
export function measure(body, maxWidth) {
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

/** When the renderer of an agent opened again is asked for: long after the view's own reads, and never for one left before. */
const CHECK_MS = 10000;

/** The kernel's root: it answers `renderer {id}` (the leg's line on `id` judges it). */
export const KERNEL = "kernel";

const sourceOf = (r) => (r !== null && typeof r === "object" && typeof r["source"] === "string" ? r["source"] : null);
const refusalOf = (r) => r !== null && typeof r === "object" && typeof r["error"] === "string";

/** How deep cards may nest under the frame the page mounted: a card, a card in that card, and
 *  so on (#515). */
export const EMBED_DEPTH = 3;

/** Why an embed of `id` is refused, under the frames `above` (its mounter first, that one's
 *  mounter next, up to the frame the page mounted): a LOOP (`id` is already shown up the
 *  chain: A embeds B embeds A) or past the depth cap. Null: it may mount. */
export function embedRefusal(above, id) {
  if (above.includes(id)) return `${id} is already shown above this card (an embed loop)`;
  if (above.length > EMBED_DEPTH) return `${id}: cards nest at most ${EMBED_DEPTH} deep`;
  return null;
}

const NAME_CSS = `.no-view{display:none;align-items:center;justify-content:center;height:100%;box-sizing:border-box;padding:12px 20px 24px;font:13px/1.45 var(--fc-font-family-sans,system-ui,sans-serif);color:var(--fc-color-text-muted,inherit);text-align:center}:host([data-host-head]) .no-view{display:flex}:host([data-host-head]) .name-only:has(+ .no-view){display:none}.name-only:has(+ .refused-why){height:auto;padding-top:24px}.refused-why{padding:0 12px 12px;font:12px var(--fc-font-family-sans,system-ui,sans-serif);color:var(--fc-color-text-muted,inherit);text-align:center;word-break:break-word}.name-only{display:flex;align-items:center;justify-content:center;height:100%;box-sizing:border-box;padding:12px;font:600 14px var(--fc-font-family-sans,system-ui,sans-serif);color:var(--fc-color-text-bright,inherit);opacity:.8;text-align:center;word-break:break-word}.view{position:relative;width:100%;height:100%;overflow:auto;box-sizing:border-box}`;

export class Renderers {
  o;
  mounted = new Map();
  /** the values `ctx.page.keep` holds, by agent id: they outlive the frames that made them */
  kept = new Map();
  /** the renderer source each agent had when it was last drawn, by agent id */
  sources = new Map();
  /** who answers `ctx.page.face`: the mounted agents list's `of(id)`; null with none; undefined while the host
   *  waits for its list */
  faces = signal(null);
  /** what each agent's view says of it (`ctx.page.head`), by agent id: who draws a head reads it */
  heads = signal(new Map());
  /** the name and the kind each mounted agent says of itself (its reflect), by agent id */
  agents = signal(new Map());
  /** whether the host said a list comes (`awaitList`): with none mounted, nothing is known yet */
  listed = false;
  embeds = 0;

  constructor(o) {
    this.o = { ...o, load: o.load ?? blobLoader, later: o.later ?? ((fn) => void setTimeout(fn, CHECK_MS)) };
  }

  /** The host mounts an agents list soon: until that list answers, `ctx.page.face` knows nothing (undefined). */
  awaitList() {
    this.listed = true;
    if (this.faces.peek() === null) this.faces.value = undefined;
  }

  /** The host has no agents list after all: `ctx.page.face` answers what `of(id)` does (the host's own pictures), else null. */
  noList(of = null) {
    this.listed = false;
    if (typeof this.faces.peek() !== "function") this.faces.value = of;
  }

  /** The frames mounted now (their keys: the agent id, or an embed's own key). */
  keys() {
    return [...this.mounted.keys()];
  }

  /** Mount agent `id`'s renderer into `host`'s shadow root (made once, kept). */
  async mount(id, host, o, key = id) {
    await this.mountAs(key, id, host, o);
  }

  async mountAs(key, agent, host, o, from = null) {
    this.unmount(key);
    const root = host.shadowRoot ?? host.attachShadow({ mode: "open" });
    const m = { key, agent, host, root, o, off: null, ears: new Set(), seq: 0, gone: false, from };
    this.mounted.set(key, m);
    await this.draw(key, m);
  }

  /** A `redraw {id}`: every frame of agent `id` swaps its module in place. */
  async redraw(id) {
    this.sources.delete(id);
    const keys = [...this.mounted].filter(([, m]) => m.agent === id).map(([k]) => k);
    await Promise.all(keys.map((k) => this.draw(k, this.mounted.get(k))));
  }

  /** Take frame `key`'s renderer down; its shadow root stays on the host, empty. */
  unmount(key, gone = false) {
    const m = this.mounted.get(key);
    if (m === undefined) return;
    m.gone = gone;
    if (gone && m.o.card !== true) this.kept.delete(m.agent);
    this.mounted.delete(key);
    if (![...this.mounted.values()].some((x) => x.agent === m.agent)) this.said(m.agent, null);
    m.seq++;
    this.release(m);
    m.root.replaceChildren();
  }

  /** Agent `id`'s view says `h` ({state, label}) of it; null: it says nothing any more. */
  said(id, h) {
    const was = this.heads.peek().get(id);
    if (h === null ? was === undefined : was !== undefined && was.state === h.state && was.label === h.label && was.since === h.since && was.chat === (h.chat === true) && was.robot === h.robot && was.mood === h.mood) return;
    const next = new Map(this.heads.peek());
    if (h === null) next.delete(id);
    else next.set(id, { state: String(h.state ?? ""), label: String(h.label ?? ""), chat: h.chat === true, robot: h.robot, mood: h.mood, since: h.since, next: h.next });
    this.heads.value = next;
  }

  release(m) {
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
  nameOnly(m, why = "") {
    const style = document.createElement("style");
    style.textContent = NAME_CSS;
    const el = document.createElement("div");
    el.className = "name-only";
    el.textContent = m.o.name;
    if (why === "") {
      // a head over it has the name already
      const none = document.createElement("div");
      none.className = "no-view";
      none.textContent = "This agent has no view of its own";
      return m.root.replaceChildren(style, el, none);
    }
    const reason = document.createElement("div");
    reason.className = "refused-why";
    reason.textContent = why;
    m.root.replaceChildren(style, el, reason);
  }

  async draw(key, m) {
    const my = ++m.seq;
    this.release(m);
    m.root.replaceChildren();
    if (m.o.hasRenderer === false) return this.nameOnly(m);
    // the agent's reflect (the kernel's own read) is asked with the module: handed in as ctx.reflect
    const reflected = this.o.calls.reflect(m.agent), had = this.sources.get(m.agent);
    const r = had !== undefined ? { source: had } : await this.o.calls.call(KERNEL, { type: "renderer", id: m.agent });
    if (my !== m.seq || this.mounted.get(key) !== m) return;
    const source = sourceOf(r);
    const why = r !== null && typeof r === "object" && typeof r["error"] === "string" ? (r["error"]) : "";
    // a read the socket cut is read again when the socket is back: no refusal, so no error line
    if (readAgain(r)) return this.cut(key, m, why);
    if (why !== "") console.error(`[renderer] ${m.agent}: ${why}`);
    if (source === null) return this.nameOnly(m, why);
    this.sources.set(m.agent, source);
    if (had !== undefined) this.o.later(() => this.check(key, m, had));
    let mod;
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
    if (readAgain(reflect)) return this.cut(key, m, reflect["error"]);
    if (m.o.card === true) this.hearGone(m, reflect);
    if (reflect !== null && typeof reflect === "object") {
      this.agents.value = new Map(this.agents.peek()).set(m.agent, { display_name: String(reflect["display_name"] ?? ""), handler_module: String(reflect["handler_module"] ?? "") });
    }
    const ctx = this.ctxOf(m, body, reflect);
    try {
      const off = await (mod.mount)(ctx);
      if (my !== m.seq || this.mounted.get(key) !== m) {
        if (typeof off === "function") off();
        return;
      }
      m.off = typeof off === "function" ? off : null;
    } catch (e) {
      console.error(`[renderer] ${m.agent}'s mount threw:`, e);
    }
  }

  /** Frame `m` was drawn from the source its agent `had`: it is drawn again when the kernel has another one. */
  async check(key, m, had) {
    const here = () => this.mounted.get(key) === m && this.sources.get(m.agent) === had;
    if (!here()) return;
    const r = await this.o.calls.call(KERNEL, { type: "renderer", id: m.agent });
    if (here() && !readAgain(r) && sourceOf(r) !== had) await this.redraw(m.agent);
  }

  /** A read of frame `m`'s view was cut: it says so, and is drawn when the socket is back. */
  cut(key, m, why) {
    this.nameOnly(m, why);
    m.ears.add(this.o.services.onReconnect(() => void this.draw(key, m)));
  }

  /** Card `m` says its agent was deleted, once the kernel tells the agent's parent so (#339): a
   *  cell's frame goes with its agent, a card stays where it was embedded. */
  hearGone(m, reflect) {
    const parent = reflect !== null && typeof reflect === "object" ? reflect["parent_id"] : null;
    if (typeof parent !== "string") return;
    m.ears.add(
      this.o.calls.watch(parent, (ev) => {
        if (ev["type"] !== "agent_deleted" || ev["id"] !== m.agent) return;
        m.gone = true;
        m.seq++;
        this.release(m);
        this.nameOnly(m, "deleted");
      }),
    );
  }

  ctxOf(m, body, reflect) {
    const { calls, bus, services, canvas, placeOf } = this.o;
    const agent = {
      call: (payload) => calls.call(m.agent, payload),
      reflect: (args) => calls.reflect(m.agent, args),
      update: (fields) => calls.call(KERNEL, { ...fields, type: "update_agent", id: m.agent }),
      gone: () => m.gone,
      on: (fn) => {
        const off = calls.watch(m.agent, fn);
        const ear = () => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
    };
    const page = {
      terminal: (c) => services.terminal(c),
      gl: (c, part) => services.gl(c, part),
      dock: (c) => services.dock(c),
      files: (c, o) => services.files(c, o),
      preview: (c, o) => services.preview(c, o),
      onReconnect: (fn) => {
        const off = services.onReconnect(fn);
        const ear = () => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
      keep: (make) => {
        if (m.o.card === true) return make();
        if (!this.kept.has(m.agent)) this.kept.set(m.agent, make());
        return this.kept.get(m.agent);
      },
      get skin() {
        return services.skin;
      },
      open: (target) => this.open(m, target),
      // a page that hosts no file list knows no path
      stat: (paths) => (typeof services.stat === "function" ? services.stat(paths) : Promise.resolve(paths.map(() => null))),
      picture: (path) => (typeof services.picture === "function" ? services.picture(path) : Promise.resolve(null)),
      head: (h) => this.said(m.agent, h),
      face: (id) => {
        const of = this.faces.value;
        return typeof of === "function" ? of(id) : of;
      },
      faces: (of) => {
        this.faces.value = of;
        const ear = () => {
          m.ears.delete(ear);
          if (this.faces.peek() === of) this.faces.value = this.listed ? undefined : null;
        };
        m.ears.add(ear);
        return ear;
      },
      jobs: (id, jobId) => calls.status(id, jobId),
      monitors: (id) => calls.monitors(id),
      schedules: (id) => calls.schedules(id),
      canvases: () => calls.call(canvas, { type: "canvases" }),
      // a watch ends with the frame that made it, even when its renderer forgets to
      watch: (id, fn) => {
        const off = calls.watch(id, fn);
        const ear = () => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
      // an embed ends with the frame that made it, even when its renderer forgets to
      mount: (id, el, eo) => {
        const off = this.embed(id, el, { frame: m, ...(eo?.open !== undefined ? { open: eo.open } : {}) });
        const ear = () => {
          m.ears.delete(ear);
          off();
        };
        m.ears.add(ear);
        return ear;
      },
    };
    // FIT: only a frame of its own moves (an embed card measures, the canvas keeps its host)
    const fit = async (o = {}) => {
      const got = measure(body, o.max_width);
      const at = m.key === m.agent && placeOf !== undefined ? placeOf(m.agent) : null;
      if (at === null) return got;
      const r = await calls.call(canvas, { type: "move", id: m.agent, x: Math.round(at.x), y: Math.round(at.y), w: got.width, h: got.height });
      if (refusalOf(r)) got.refusal = r;
      return got;
    };
    return { id: m.agent, root: m.root, body, reflect, fit, agent, bus: bus.scoped(m.agent), page };
  }

  /** ANOTHER agent's renderer into `el` (an embed card): its own key, its own shadow root.
   *  `from` is the mount that makes it, and the mounter's `open` if it takes the opens. Its way
   *  out takes `gone` (as `unmount`): true when the agent itself went, so its view asks it nothing more. */
  embed(id, el, from = null) {
    const key = `${id}#embed${++this.embeds}`;
    const above = [];
    for (let link = from; link !== null; link = link.frame.from) above.push(link.frame.agent);
    // a loop or past the cap: the card shows why, and its renderer is never asked for
    const refused = embedRefusal(above, id);
    if (refused !== null) console.error(`[renderer] ${refused}`);
    void this.mountAs(key, id, el, refused === null ? { name: id, card: true } : { name: refused, hasRenderer: false, card: true }, from);
    return (gone = false) => this.unmount(key, gone);
  }

  /** `ctx.page.open` of frame `m`: the mounter that mounted it takes it; a mount with no
   *  `open` passes it to the mounter above; past the last mounter, the page host. */
  open(m, target) {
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
