import { test } from "node:test";
import assert from "node:assert/strict";
import { EMBED_DEPTH, Renderers, embedRefusal, measure } from "../src/client/renderers.ts";
import type { Calls, GlFn, PageServices, RendererCtx } from "../src/client/renderers.ts";
import { Bus } from "../src/client/bus.ts";

// THE RENDERER MOUNT (waves §1.5): the renderer gets a shadow root on the frame body and
// its ctx; a `redraw` swaps the module in place (the old unmount runs, the root stays);
// no renderer shows the agent's name; `ctx.agent.call` is the agent's own verb; the
// agent's plain `reflect` comes in as `ctx.reflect`; `ctx.fit` measures the body and
// asks the canvas to `move` the frame to that size; `ctx.page.gl` takes a gl source.

// a DOM just big enough: elements with children, classes, text and one shadow root
class Root {
  readonly host: El;
  children: El[] = [];
  constructor(host: El) {
    this.host = host;
  }
  replaceChildren(...c: El[]): void {
    this.children = c;
  }
  prepend(...c: El[]): void {
    this.children = [...c, ...this.children];
  }
  find(cls: string): El | undefined {
    return this.children.find((c) => c.className === cls);
  }
}
// what a body draws, for `measure`: its width when nothing wraps, the narrowest it can
// be, and its height at a given width
interface Natural {
  w: number;
  minW: number;
  h: (width: number) => number;
}
const px = (v: string | undefined): number => parseFloat(v ?? "") || 0;
class El {
  readonly tagName: string;
  className = "";
  textContent = "";
  children: El[] = [];
  shadowRoot: Root | null = null;
  style: Record<string, string> = {};
  natural: Natural = { w: 0, minW: 0, h: () => 0 };
  get offsetWidth(): number {
    return this.style["width"] === "max-content" ? this.natural.w : px(this.style["width"]);
  }
  get offsetHeight(): number {
    return this.style["height"] === "auto" ? this.natural.h(this.offsetWidth) : px(this.style["height"]);
  }
  get clientWidth(): number {
    return this.offsetWidth;
  }
  get clientHeight(): number {
    return this.offsetHeight;
  }
  get scrollWidth(): number {
    return Math.max(this.natural.minW, this.clientWidth);
  }
  get scrollHeight(): number {
    return Math.max(this.natural.h(this.offsetWidth), this.clientHeight);
  }
  constructor(tag: string) {
    this.tagName = tag.toUpperCase();
  }
  attachShadow(): Root {
    if (this.shadowRoot !== null) throw new Error("a shadow root is attached once");
    this.shadowRoot = new Root(this);
    return this.shadowRoot;
  }
  appendChild(c: El): El {
    this.children.push(c);
    return c;
  }
}
(globalThis as unknown as { document: unknown }).document = { createElement: (t: string) => new El(t) };

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

interface RigOptions {
  placeOf?: (id: string) => { x: number; y: number } | null;
  /** the canvas's answer to a `move` */
  moved?: unknown;
  gl?: (ctx: RendererCtx, part: GlFn | string) => () => void;
  /** the kernel's refusal of `renderer {id}`, by id */
  refuse?: Record<string, string>;
}

function rig(sources: Record<string, string | null>, modules: Record<string, { mount: (ctx: RendererCtx) => unknown }>, o: RigOptions = {}) {
  const sent: Array<[string, Record<string, unknown>]> = [];
  const reflected: Array<[string, Record<string, unknown> | undefined]> = [];
  const watching: string[] = [];
  const calls: Calls = {
    call: async (target, payload) => {
      sent.push([target, payload]);
      const no = o.refuse?.[String(payload["id"])];
      if (payload["type"] === "renderer" && no !== undefined) return { error: no, reason: "not_allowed" };
      if (payload["type"] === "renderer") return { id: payload["id"], source: sources[String(payload["id"])] ?? null };
      if (payload["type"] === "move") return o.moved ?? { ok: true };
      return { ok: true };
    },
    answer: async (person, re, answer) => {
      sent.push([person, { type: "answer_inquiry", re, answer }]);
      return { answered: true };
    },
    status: async (target) => {
      sent.push([target, { type: "status" }]);
      return { jobs: [] };
    },
    schedules: async (target) => {
      sent.push([target, { type: "list" }]);
      return { schedules: [] };
    },
    reflect: async (target, args) => {
      reflected.push([target, args]);
      return { id: target, sentence: `${target} reflected`, n: reflected.length };
    },
    watch: (src) => {
      watching.push(src);
      return () => watching.splice(watching.indexOf(src), 1);
    },
  };
  const services: PageServices = {
    terminal: () => () => {},
    gl: o.gl ?? (() => () => {}),
    files: () => () => {},
    preview: () => () => {},
    onReconnect: () => () => {},
    skin: ":root{}",
  };
  const r = new Renderers({
    calls,
    bus: new Bus("canvas_root", { channel: () => null }),
    canvas: "canvas_root",
    services,
    load: async (src) => modules[src]!,
    ...(o.placeOf !== undefined ? { placeOf: o.placeOf } : {}),
  });
  return { r, sent, reflected, watching };
}

test("mount_gets_a_shadow_root_and_ctx", async () => {
  let seen: RendererCtx | null = null;
  const { r, sent } = rig({ panel_1: "A" }, { A: { mount: (ctx) => void (seen = ctx) } });
  const host = new El("div");
  await r.mount("panel_1", host as unknown as HTMLElement, { name: "panel" });
  assert.deepEqual(sent[0], ["kernel", { type: "renderer", id: "panel_1" }], "the source is the kernel's `renderer` answer");
  const root = host.shadowRoot!;
  assert.ok(root !== null, "the frame body is a shadow host");
  const ctx = seen as unknown as RendererCtx;
  assert.equal(ctx.id, "panel_1");
  assert.equal(ctx.root as unknown, root);
  assert.equal((ctx.body as unknown as El).className, "view");
  assert.ok(root.children.includes(ctx.body as unknown as El), "the body is in the shadow root");
  assert.equal(ctx.page.skin, ":root{}");
  assert.equal(typeof ctx.page.terminal, "function");
  assert.equal(typeof ctx.page.mount, "function");
  assert.equal(typeof ctx.bus.post, "function");
});

test("redraw_swaps_in_place_and_calls_unmount", async () => {
  const sources: Record<string, string> = { p: "A" };
  const log: string[] = [];
  const { r, watching } = rig(sources, {
    A: {
      mount: (ctx) => {
        log.push("mount A");
        ctx.agent.on(() => {});
        return () => log.push("unmount A");
      },
    },
    B: { mount: () => void log.push("mount B") },
  });
  const host = new El("div");
  await r.mount("p", host as unknown as HTMLElement, { name: "p" });
  const root = host.shadowRoot;
  assert.deepEqual(watching, ["p"], "A listens to its agent");
  sources["p"] = "B";
  await r.redraw("p");
  assert.deepEqual(log, ["mount A", "unmount A", "mount B"]);
  assert.equal(host.shadowRoot, root, "the same shadow root: the frame stays");
  assert.deepEqual(watching, [], "what A listened to ended with it");
});

test("no_renderer_shows_the_name_only", async () => {
  const { r, sent, reflected } = rig({ q: null }, {});
  const known = new El("div");
  await r.mount("x", known as unknown as HTMLElement, { name: "my agent", hasRenderer: false });
  assert.equal(sent.length, 0, "known to have none: nothing is asked");
  assert.equal(known.shadowRoot!.find("name-only")?.textContent, "my agent");
  const asked = new El("div");
  await r.mount("q", asked as unknown as HTMLElement, { name: "q agent" });
  assert.equal(asked.shadowRoot!.find("name-only")?.textContent, "q agent", "source null: the name");
  assert.deepEqual(reflected, [], "a name-only frame reads no reflect");
});

test("a_refused_renderer_says_the_same_reason_in_a_cell_and_in_a_card", async () => {
  // #515: a cell and an embed card both draw through the one mount: the kernel's refusal of the
  // agent's `renderer` is said under its name, word for word, in both
  const why = "canvas_ws may not call renderer on secret";
  const card = new El("div");
  const { r, reflected } = rig({ chat: "C" }, { C: { mount: (c) => void c.page.mount("secret", card as unknown as HTMLElement) } }, { refuse: { secret: why } });
  const err = console.error;
  const said: unknown[] = [];
  console.error = (...a: unknown[]) => void said.push(a.join(" "));
  const cell = new El("div");
  try {
    await r.mount("secret", cell as unknown as HTMLElement, { name: "secret" });
    await r.mount("chat", new El("div") as unknown as HTMLElement, { name: "chat" });
    for (let i = 0; i < 4; i++) await flush();
  } finally {
    console.error = err;
  }
  assert.equal(cell.shadowRoot!.find("name-only")?.textContent, "secret");
  assert.equal(cell.shadowRoot!.find("refused-why")?.textContent, why);
  assert.equal(card.shadowRoot!.find("name-only")?.textContent, "secret");
  assert.equal(card.shadowRoot!.find("refused-why")?.textContent, why, "the card says the cell's reason");
  assert.deepEqual(reflected.map(([t]) => t), ["chat"], "a refused frame reads no reflect");
  // no refusal: the name alone
  const plain = new El("div");
  await r.mount("q", plain as unknown as HTMLElement, { name: "q" });
  assert.equal(plain.shadowRoot!.find("refused-why"), undefined);
  assert.equal(said.length, 2);
});

test("agent_call_is_the_agents_own_verb", async () => {
  let ctx: RendererCtx | null = null;
  const { r, sent } = rig({ term_1: "T" }, { T: { mount: (c) => void (ctx = c) } });
  await r.mount("term_1", new El("div") as unknown as HTMLElement, { name: "t" });
  const out = await (ctx as unknown as RendererCtx).agent.call({ type: "status" });
  assert.deepEqual(sent[sent.length - 1], ["term_1", { type: "status" }], "to the renderer's own agent, as its own verb");
  assert.deepEqual(out, { ok: true });
  // unmounted: the root is emptied and the renderer's ears end
  r.unmount("term_1");
  await flush();
  assert.deepEqual(r.keys(), []);
});

test("page_answer_goes_to_the_person_not_the_agent", async () => {
  let ctx: RendererCtx | null = null;
  const { r, sent } = rig({ chat_1: "C" }, { C: { mount: (c) => void (ctx = c) } });
  await r.mount("chat_1", new El("div") as unknown as HTMLElement, { name: "c" });
  const out = await (ctx as unknown as RendererCtx).page.answer("user", 7, "yes");
  assert.deepEqual(sent[sent.length - 1], ["user", { type: "answer_inquiry", re: 7, answer: "yes" }], "the page's own call on the person, not a call on the chat");
  assert.deepEqual(out, { answered: true });
});

// #1002: the agent list reads an exec agent's jobs and a scheduler's schedules as the page's leg,
// each its own verb on that agent (`status`, `list`), never a call on the list itself
test("page_jobs_and_schedules_are_the_legs_own_reads_of_the_holder", async () => {
  let ctx: RendererCtx | null = null;
  const { r, sent } = rig({ agents: "L" }, { L: { mount: (c) => void (ctx = c) } });
  await r.mount("agents", new El("div") as unknown as HTMLElement, { name: "agents" });
  const page = (ctx as unknown as RendererCtx).page;
  assert.deepEqual(await page.jobs("worker_exec"), { jobs: [] });
  assert.deepEqual(sent[sent.length - 1], ["worker_exec", { type: "status" }]);
  assert.deepEqual(await page.schedules("cadencer"), { schedules: [] });
  assert.deepEqual(sent[sent.length - 1], ["cadencer", { type: "list" }]);
});

// #1002: a watch of another agent ends with the frame that made it, as its own events' ear does
test("page_watch_of_another_agent_ends_with_the_frame", async () => {
  let ctx: RendererCtx | null = null;
  const { r, watching } = rig({ agents: "L" }, { L: { mount: (c) => void (ctx = c) } });
  await r.mount("agents", new El("div") as unknown as HTMLElement, { name: "agents" });
  const page = (ctx as unknown as RendererCtx).page;
  const off = page.watch("worker_exec", () => {});
  page.watch("cadencer", () => {});
  assert.deepEqual([...watching].sort(), ["cadencer", "worker_exec"]);
  off();
  assert.deepEqual(watching, ["cadencer"], "its own off ends one watch");
  r.unmount("agents");
  await flush();
  assert.deepEqual(watching, [], "the frame's end ends the rest");
});

test("ctx_reflect_is_the_plain_reflect_read_before_mount", async () => {
  let ctx: RendererCtx | null = null;
  const { r, sent, reflected } = rig({ p: "A" }, { A: { mount: (c) => void (ctx = c) } });
  await r.mount("p", new El("div") as unknown as HTMLElement, { name: "p" });
  const c = ctx as unknown as RendererCtx;
  assert.deepEqual(reflected, [["p", undefined]], "the page reads the agent's own reflect");
  assert.deepEqual(c.reflect, { id: "p", sentence: "p reflected", n: 1 }, "handed in as ctx.reflect");
  assert.ok(!sent.some(([, p]) => p["type"] === "reflect"), "the reflect is no agent.call");
  assert.deepEqual(await c.agent.reflect({ tree: true }), { id: "p", sentence: "p reflected", n: 2 }, "agent.reflect reads it again");
  assert.deepEqual(reflected[1], ["p", { tree: true }]);
  // a redraw reads it afresh
  await r.redraw("p");
  assert.equal(((ctx as unknown as RendererCtx).reflect as Record<string, unknown>)["n"], 3);
});

test("measure_is_the_natural_size_wrapped_at_max_width", () => {
  const body = new El("div");
  body.style = { width: "", height: "", overflow: "" };
  // a 640×360 box in 8px padding: 656×376 at any width it fits
  body.natural = { w: 656, minW: 656, h: () => 376 };
  assert.deepEqual(measure(body as unknown as HTMLElement), { width: 656, height: 376, overflowed: false });
  assert.deepEqual(body.style, { width: "", height: "", overflow: "" }, "the body's style is put back");
  // a paragraph: 2400 wide unwrapped, it wraps at 400 into 6× the lines
  const text = new El("div");
  text.natural = { w: 2400, minW: 120, h: (w) => Math.ceil(2400 / w) * 20 };
  assert.deepEqual(measure(text as unknown as HTMLElement, 400), { width: 400, height: 120, overflowed: false });
  // a box that cannot wrap below 656: kept at 400, it overflows
  assert.equal(measure(body as unknown as HTMLElement, 400).overflowed, true);
});

test("fit_moves_the_frame_to_the_measured_size_where_it_is", async () => {
  let ctx: RendererCtx | null = null;
  const { r, sent } = rig({ sb: "B" }, { B: { mount: (c) => void (ctx = c) } }, { placeOf: (id) => (id === "sb" ? { x: 100.4, y: 99.6 } : null) });
  await r.mount("sb", new El("div") as unknown as HTMLElement, { name: "sb" });
  const c = ctx as unknown as RendererCtx;
  (c.body as unknown as El).natural = { w: 656, minW: 656, h: () => 376 };
  const got = await c.fit();
  assert.deepEqual(got, { width: 656, height: 376, overflowed: false });
  assert.deepEqual(sent[sent.length - 1], ["canvas_root", { type: "move", id: "sb", x: 100, y: 100, w: 656, h: 376 }], "the canvas's own move, x/y kept");
});

test("fit_says_a_refusal_and_an_embed_or_unplaced_frame_asks_nothing", async () => {
  let ctx: RendererCtx | null = null;
  const refusal = { error: "sb is not a child of canvas_root", reason: "not_found" };
  const placed = rig({ sb: "B" }, { B: { mount: (c) => void (ctx = c) } }, { placeOf: () => ({ x: 0, y: 0 }), moved: refusal });
  await placed.r.mount("sb", new El("div") as unknown as HTMLElement, { name: "sb" });
  assert.deepEqual((await (ctx as unknown as RendererCtx).fit()).refusal, refusal, "the canvas refused: said");
  // an embed card measures only: the frame it sits in is another agent's
  let card: RendererCtx | null = null;
  const embedded = rig({ chat: "C", card: "D" }, { C: { mount: (c) => void c.page.mount("card", new El("div") as unknown as HTMLElement) }, D: { mount: (c) => void (card = c) } }, { placeOf: () => ({ x: 0, y: 0 }) });
  await embedded.r.mount("chat", new El("div") as unknown as HTMLElement, { name: "chat" });
  await flush();
  await flush();
  const before = embedded.sent.length;
  await (card as unknown as RendererCtx).fit({ max_width: 300 });
  assert.equal(embedded.sent.length, before, "no move for an embed");
  // no placement (a page that holds none): no move either
  let lone: RendererCtx | null = null;
  const unplaced = rig({ x: "X" }, { X: { mount: (c) => void (lone = c) } });
  await unplaced.r.mount("x", new El("div") as unknown as HTMLElement, { name: "x" });
  const n = unplaced.sent.length;
  await (lone as unknown as RendererCtx).fit();
  assert.equal(unplaced.sent.length, n);
});

test("page_gl_takes_the_cells_gl_source", async () => {
  const parts: Array<[string, GlFn | string]> = [];
  const { r } = rig({ g: "G" }, { G: { mount: (c) => c.page.gl(c, "scene.add(1);") } }, { gl: (c, part) => (parts.push([c.id, part]), () => parts.push(["gone", ""])) });
  await r.mount("g", new El("div") as unknown as HTMLElement, { name: "g" });
  assert.deepEqual(parts, [["g", "scene.add(1);"]], "the source goes to the page's shared scene as is");
  r.unmount("g");
  assert.deepEqual(parts[1], ["gone", ""], "the part leaves with the renderer");
});

test("embed_refusal_is_a_loop_or_past_the_depth_cap", () => {
  assert.equal(embedRefusal([], "a"), null, "the page's own embed");
  assert.equal(embedRefusal(["b", "a"], "c"), null);
  assert.match(embedRefusal(["b", "a"], "a") ?? "", /a is already shown above this card \(an embed loop\)/);
  assert.equal(embedRefusal(Array.from({ length: EMBED_DEPTH }, (_, i) => `f${i}`), "x"), null, "a card at the cap mounts");
  assert.match(embedRefusal(Array.from({ length: EMBED_DEPTH + 1 }, (_, i) => `f${i}`), "x") ?? "", new RegExp(`at most ${EMBED_DEPTH} deep`));
});

test("an_embed_loop_shows_why_and_never_asks_for_the_renderer", async () => {
  // A embeds B, B embeds A: the second A is refused, and nothing loops
  const { r, sent } = rig({ a: "A", b: "B" }, {
    A: { mount: (c) => void c.page.mount("b", new El("div") as unknown as HTMLElement) },
    B: { mount: (c) => void c.page.mount("a", inner as unknown as HTMLElement) },
  });
  const inner = new El("div");
  const err = console.error;
  const said: unknown[] = [];
  console.error = (...a: unknown[]) => void said.push(a.join(" "));
  try {
    await r.mount("a", new El("div") as unknown as HTMLElement, { name: "a" });
    for (let i = 0; i < 6; i++) await flush();
  } finally {
    console.error = err;
  }
  assert.equal(inner.shadowRoot!.find("name-only")?.textContent, "a is already shown above this card (an embed loop)");
  assert.equal(sent.filter(([, p]) => p["type"] === "renderer").length, 2, "a and b asked once each, the looped a never");
  assert.equal(r.keys().length, 3, "the frame, b's card and the refused card");
  assert.match(String(said[0]), /embed loop/);
});

test("page_keep_holds_one_value_per_agent_over_unmount_and_reconnect_ends_with_the_frame", async () => {
  const seen: RendererCtx[] = [];
  const { r } = rig({ chat_1: "C" }, { C: { mount: (c) => void seen.push(c) } });
  const host = new El("div");
  await r.mount("chat_1", host as unknown as HTMLElement, { name: "c" });
  const first = seen[0]!.page.keep(() => ({ queued: ["M2"] }));
  assert.equal(seen[0]!.page.keep(() => ({ queued: [] })), first, "the same value while mounted");
  r.unmount("chat_1");
  await r.mount("chat_1", host as unknown as HTMLElement, { name: "c" });
  assert.equal(seen[1]!.page.keep(() => ({ queued: [] })), first, "and after the frame went and mounted again");
  r.unmount("chat_1", true);
  await r.mount("chat_1", host as unknown as HTMLElement, { name: "c" });
  assert.notEqual(seen[2]!.page.keep(() => ({ queued: [] })), first, "an agent the canvas dropped starts anew");
  let back = 0;
  const off = seen[2]!.page.onReconnect(() => void back++);
  assert.equal(typeof off, "function");
});
