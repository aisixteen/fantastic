import { test } from "node:test";
import assert from "node:assert/strict";
import { EMBED_DEPTH, Renderers, embedRefusal, measure } from "../src/client/renderers.js";
import { Bus } from "../src/client/bus.js";
import { fakePage } from "./testkit.js";

// THE RENDERER MOUNT (waves §1.5): the renderer gets a shadow root on the frame body and
// its ctx; a `redraw` swaps the module in place (the old unmount runs, the root stays);
// no renderer shows the agent's name; `ctx.agent.call` is the agent's own verb; the
// agent's plain `reflect` comes in as `ctx.reflect`; `ctx.fit` measures the body and
// asks the canvas to `move` the frame to that size; `ctx.page.gl` takes a gl source.

// a DOM just big enough: elements with children, classes, text and one shadow root
class Root {
  host;
  children = [];
  constructor(host) {
    this.host = host;
  }
  replaceChildren(...c) {
    this.children = c;
  }
  prepend(...c) {
    this.children = [...c, ...this.children];
  }
  find(cls) {
    return this.children.find((c) => c.className === cls);
  }
}
const px = (v) => parseFloat(v ?? "") || 0;
class El {
  tagName;
  className = "";
  textContent = "";
  children = [];
  shadowRoot = null;
  style = {};
  natural = { w: 0, minW: 0, h: () => 0 };
  get offsetWidth() {
    return this.style["width"] === "max-content" ? this.natural.w : px(this.style["width"]);
  }
  get offsetHeight() {
    return this.style["height"] === "auto" ? this.natural.h(this.offsetWidth) : px(this.style["height"]);
  }
  get clientWidth() {
    return this.offsetWidth;
  }
  get clientHeight() {
    return this.offsetHeight;
  }
  get scrollWidth() {
    return Math.max(this.natural.minW, this.clientWidth);
  }
  get scrollHeight() {
    return Math.max(this.natural.h(this.offsetWidth), this.clientHeight);
  }
  constructor(tag) {
    this.tagName = tag.toUpperCase();
  }
  attachShadow() {
    if (this.shadowRoot !== null) throw new Error("a shadow root is attached once");
    this.shadowRoot = new Root(this);
    return this.shadowRoot;
  }
  appendChild(c) {
    this.children.push(c);
    return c;
  }
}
globalThis.document = { createElement: (t) => new El(t) };

const flush = () => new Promise((r) => setTimeout(r, 0));

function rig(sources, modules, o = {}) {
  const sent = [];
  const reflected = [];
  const watching = [];
  const ears = [];
  const calls = {
    call: async (target, payload) => {
      sent.push([target, payload]);
      const cut = payload["type"] === "renderer" ? o.cut?.("renderer") : null;
      if (cut) return cut;
      const no = o.refuse?.[String(payload["id"])];
      if (payload["type"] === "renderer" && no !== undefined) return { error: no, reason: "not_allowed" };
      if (payload["type"] === "renderer") return { id: payload["id"], source: sources[String(payload["id"])] ?? null };
      if (payload["type"] === "move") return o.moved ?? { ok: true };
      return { ok: true };
    },
    status: async (target, jobId) => {
      sent.push([target, typeof jobId === "number" ? { type: "status", job_id: jobId } : { type: "status" }]);
      return { jobs: [] };
    },
    monitors: async (target) => {
      sent.push([target, { type: "monitors" }]);
      return { monitors: [] };
    },
    schedules: async (target) => {
      sent.push([target, { type: "list" }]);
      return { schedules: [] };
    },
    reflect: async (target, args) => {
      reflected.push([target, args]);
      const cut = o.cut?.("reflect");
      if (cut) return cut;
      return { id: target, ...(o.parent !== undefined ? { parent_id: o.parent } : {}), sentence: `${target} reflected`, n: reflected.length };
    },
    watch: (src, fn) => {
      watching.push(src);
      ears.push([src, fn]);
      return () => watching.splice(watching.indexOf(src), 1);
    },
  };
  const services = {
    terminal: () => () => {},
    gl: o.gl ?? (() => () => {}),
    files: () => () => {},
    preview: () => () => {},
    onReconnect: o.onReconnect ?? (() => () => {}),
    skin: ":root{}",
  };
  const r = new Renderers({
    calls,
    bus: new Bus("canvas_root", { channel: () => null }),
    canvas: "canvas_root",
    services,
    load: async (src) => modules[src],
    later: (fn) => void (o.later ?? []).push(fn),
    ...(o.placeOf !== undefined ? { placeOf: o.placeOf } : {}),
  });
  return { r, sent, reflected, watching, emit: (src, ev) => ears.filter(([s]) => s === src).forEach(([, fn]) => fn(ev)) };
}

test("mount_gets_a_shadow_root_and_ctx", async () => {
  let seen = null;
  const { r, sent } = rig({ panel_1: "A" }, { A: { mount: (ctx) => void (seen = ctx) } });
  const host = new El("div");
  await r.mount("panel_1", host, { name: "panel" });
  assert.deepEqual(sent[0], ["kernel", { type: "renderer", id: "panel_1" }], "the source is the kernel's `renderer` answer");
  const root = host.shadowRoot;
  assert.ok(root !== null, "the frame body is a shadow host");
  const ctx = seen;
  assert.equal(ctx.id, "panel_1");
  assert.equal(ctx.root, root);
  assert.equal(ctx.body.className, "view");
  assert.ok(root.children.includes(ctx.body), "the body is in the shadow root");
  assert.equal(ctx.page.skin, ":root{}");
  assert.equal(typeof ctx.page.terminal, "function");
  assert.equal(typeof ctx.page.mount, "function");
  assert.equal(typeof ctx.bus.post, "function");
});

test("redraw_swaps_in_place_and_calls_unmount", async () => {
  const sources = { p: "A" };
  const log = [];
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
  await r.mount("p", host, { name: "p" });
  const root = host.shadowRoot;
  assert.deepEqual(watching, ["p"], "A listens to its agent");
  sources["p"] = "B";
  await r.redraw("p");
  assert.deepEqual(log, ["mount A", "unmount A", "mount B"]);
  assert.equal(host.shadowRoot, root, "the same shadow root: the frame stays");
  assert.deepEqual(watching, [], "what A listened to ended with it");
});

// a chat opened again waited for its renderer each time, over a slow line half a second and more (#1509)
test("an_agent_opened_again_is_drawn_at_once_from_what_it_had_and_swaps_when_the_kernel_has_another_renderer", async () => {
  const sources = { p: "A", other: "B" }, log = [], later = [];
  const mod = (name) => ({ mount: () => (log.push(`mount ${name}`), () => log.push(`unmount ${name}`)) });
  const { r, sent } = rig(sources, { A: mod("A"), A2: mod("A2"), B: mod("B") }, { later });
  const asked = () => sent.filter(([, p]) => p.type === "renderer").map(([, p]) => p.id);
  const host = new El("div");
  await r.mount("p", host, { name: "p" });
  r.unmount("p");
  await r.mount("p", host, { name: "p" });
  assert.deepEqual([log, asked()], [["mount A", "unmount A", "mount A"], ["p"]], "drawn again, the kernel not asked");
  // asked later: the same one changes nothing
  await later.shift()();
  assert.deepEqual([log.length, asked()], [3, ["p", "p"]]);
  // left before it is asked: it is not
  r.unmount("p");
  await r.mount("p", host, { name: "p" });
  r.unmount("p");
  await later.shift()();
  assert.equal(asked().length, 2);
  // another one by then: it swaps in place
  sources.p = "A2";
  await r.mount("p", host, { name: "p" });
  await later.shift()();
  assert.deepEqual(log.slice(-3), ["mount A", "unmount A", "mount A2"]);
  // told by the canvas (`redraw`) it is asked at once
  sources.p = "B";
  await r.redraw("p");
  assert.deepEqual(log.slice(-2), ["unmount A2", "mount B"]);
});

test("no_renderer_shows_the_name_only", async () => {
  const { r, sent, reflected } = rig({ q: null }, {});
  const known = new El("div");
  await r.mount("x", known, { name: "my agent", hasRenderer: false });
  assert.equal(sent.length, 0, "known to have none: nothing is asked");
  assert.equal(known.shadowRoot.find("name-only")?.textContent, "my agent");
  const asked = new El("div");
  await r.mount("q", asked, { name: "q agent" });
  assert.equal(asked.shadowRoot.find("name-only")?.textContent, "q agent", "source null: the name");
  assert.deepEqual(reflected.map(([t]) => t), ["q"], "known to have none, it reads no reflect; else the two are asked together");
});

test("a_refused_renderer_says_the_same_reason_in_a_cell_and_in_a_card", async () => {
  // #515: a cell and an embed card both draw through the one mount: the kernel's refusal of the
  // agent's `renderer` is said under its name, word for word, in both
  const why = "canvas_ws may not call renderer on secret";
  const card = new El("div");
  const { r, reflected } = rig({ chat: "C" }, { C: { mount: (c) => void c.page.mount("secret", card) } }, { refuse: { secret: why } });
  const err = console.error;
  const said = [];
  console.error = (...a) => void said.push(a.join(" "));
  const cell = new El("div");
  try {
    await r.mount("secret", cell, { name: "secret" });
    await r.mount("chat", new El("div"), { name: "chat" });
    for (let i = 0; i < 4; i++) await flush();
  } finally {
    console.error = err;
  }
  assert.equal(cell.shadowRoot.find("name-only")?.textContent, "secret");
  assert.equal(cell.shadowRoot.find("refused-why")?.textContent, why);
  assert.equal(card.shadowRoot.find("name-only")?.textContent, "secret");
  assert.equal(card.shadowRoot.find("refused-why")?.textContent, why, "the card says the cell's reason");
  assert.deepEqual(reflected.map(([t]) => t), ["secret", "chat", "secret"], "one reflect a frame");
  // no refusal: the name alone
  const plain = new El("div");
  await r.mount("q", plain, { name: "q" });
  assert.equal(plain.shadowRoot.find("refused-why"), undefined);
  assert.equal(said.length, 2);
});

test("agent_update_is_the_kernels_update_of_the_agents_own_record", async () => {
  let ctx = null;
  const { r, sent } = rig({ skin: "S" }, { S: { mount: (c) => void (ctx = c) } });
  await r.mount("skin", new El("div"), { name: "skin" });
  assert.deepEqual(await ctx.agent.update({ skin: "day", id: "other", type: "delete_agent" }), { ok: true });
  assert.deepEqual(sent[sent.length - 1], ["kernel", { skin: "day", type: "update_agent", id: "skin" }], "of its own agent only");
});

test("agent_call_is_the_agents_own_verb", async () => {
  let ctx = null;
  const { r, sent } = rig({ term_1: "T" }, { T: { mount: (c) => void (ctx = c) } });
  await r.mount("term_1", new El("div"), { name: "t" });
  const out = await ctx.agent.call({ type: "status" });
  assert.deepEqual(sent[sent.length - 1], ["term_1", { type: "status" }], "to the renderer's own agent, as its own verb");
  assert.deepEqual(out, { ok: true });
  // unmounted: the root is emptied and the renderer's ears end
  r.unmount("term_1");
  await flush();
  assert.deepEqual(r.keys(), []);
});

// #1002: the agent list reads an exec agent's jobs and a scheduler's schedules as the page's leg,
// each its own verb on that agent (`status`, `list`), never a call on the list itself
test("page_jobs_and_schedules_are_the_legs_own_reads_of_the_holder", async () => {
  let ctx = null;
  const { r, sent } = rig({ agents: "L" }, { L: { mount: (c) => void (ctx = c) } });
  await r.mount("agents", new El("div"), { name: "agents" });
  const page = ctx.page;
  assert.deepEqual(await page.jobs("box"), { jobs: [] });
  assert.deepEqual(sent[sent.length - 1], ["box", { type: "status" }]);
  assert.deepEqual(await page.schedules("timer"), { schedules: [] });
  assert.deepEqual(sent[sent.length - 1], ["timer", { type: "list" }]);
  // #1290: one job's full row, and the agent's monitors, the same way
  await page.jobs("box", 7);
  assert.deepEqual(sent[sent.length - 1], ["box", { type: "status", job_id: 7 }]);
  assert.deepEqual(await page.monitors("box"), { monitors: [] });
  assert.deepEqual(sent[sent.length - 1], ["box", { type: "monitors" }]);
  // #1467: the canvases, asked of the canvas the page opened
  await page.canvases();
  assert.deepEqual(sent[sent.length - 1], ["canvas_root", { type: "canvases" }]);
});

// #1002: a watch of another agent ends with the frame that made it, as its own events' ear does
test("page_watch_of_another_agent_ends_with_the_frame", async () => {
  let ctx = null;
  const { r, watching } = rig({ agents: "L" }, { L: { mount: (c) => void (ctx = c) } });
  await r.mount("agents", new El("div"), { name: "agents" });
  const page = ctx.page;
  const off = page.watch("box", () => {});
  page.watch("timer", () => {});
  assert.deepEqual([...watching].sort(), ["box", "timer"]);
  off();
  assert.deepEqual(watching, ["timer"], "its own off ends one watch");
  r.unmount("agents");
  await flush();
  assert.deepEqual(watching, [], "the frame's end ends the rest");
});

test("ctx_reflect_is_the_plain_reflect_read_before_mount", async () => {
  let ctx = null;
  const { r, sent, reflected } = rig({ p: "A" }, { A: { mount: (c) => void (ctx = c) } });
  await r.mount("p", new El("div"), { name: "p" });
  const c = ctx;
  assert.deepEqual(reflected, [["p", undefined]], "the page reads the agent's own reflect");
  assert.deepEqual(c.reflect, { id: "p", sentence: "p reflected", n: 1 }, "handed in as ctx.reflect");
  assert.ok(!sent.some(([, p]) => p["type"] === "reflect"), "the reflect is no agent.call");
  assert.deepEqual(await c.agent.reflect({ tree: true }), { id: "p", sentence: "p reflected", n: 2 }, "agent.reflect reads it again");
  assert.deepEqual(reflected[1], ["p", { tree: true }]);
  // a redraw reads it afresh
  await r.redraw("p");
  assert.equal((ctx.reflect)["n"], 3);
});

test("measure_is_the_natural_size_wrapped_at_max_width", () => {
  const body = new El("div");
  body.style = { width: "", height: "", overflow: "" };
  // a 640×360 box in 8px padding: 656×376 at any width it fits
  body.natural = { w: 656, minW: 656, h: () => 376 };
  assert.deepEqual(measure(body), { width: 656, height: 376, overflowed: false });
  assert.deepEqual(body.style, { width: "", height: "", overflow: "" }, "the body's style is put back");
  // a paragraph: 2400 wide unwrapped, it wraps at 400 into 6× the lines
  const text = new El("div");
  text.natural = { w: 2400, minW: 120, h: (w) => Math.ceil(2400 / w) * 20 };
  assert.deepEqual(measure(text, 400), { width: 400, height: 120, overflowed: false });
  // a box that cannot wrap below 656: kept at 400, it overflows
  assert.equal(measure(body, 400).overflowed, true);
});

test("fit_moves_the_frame_to_the_measured_size_where_it_is", async () => {
  let ctx = null;
  const { r, sent } = rig({ sb: "B" }, { B: { mount: (c) => void (ctx = c) } }, { placeOf: (id) => (id === "sb" ? { x: 100.4, y: 99.6 } : null) });
  await r.mount("sb", new El("div"), { name: "sb" });
  const c = ctx;
  c.body.natural = { w: 656, minW: 656, h: () => 376 };
  const got = await c.fit();
  assert.deepEqual(got, { width: 656, height: 376, overflowed: false });
  assert.deepEqual(sent[sent.length - 1], ["canvas_root", { type: "move", id: "sb", x: 100, y: 100, w: 656, h: 376 }], "the canvas's own move, x/y kept");
});

test("fit_says_a_refusal_and_an_embed_or_unplaced_frame_asks_nothing", async () => {
  let ctx = null;
  const refusal = { error: "sb is not a child of canvas_root", reason: "not_found" };
  const placed = rig({ sb: "B" }, { B: { mount: (c) => void (ctx = c) } }, { placeOf: () => ({ x: 0, y: 0 }), moved: refusal });
  await placed.r.mount("sb", new El("div"), { name: "sb" });
  assert.deepEqual((await ctx.fit()).refusal, refusal, "the canvas refused: said");
  // an embed card measures only: the frame it sits in is another agent's
  let card = null;
  const embedded = rig({ chat: "C", card: "D" }, { C: { mount: (c) => void c.page.mount("card", new El("div")) }, D: { mount: (c) => void (card = c) } }, { placeOf: () => ({ x: 0, y: 0 }) });
  await embedded.r.mount("chat", new El("div"), { name: "chat" });
  await flush();
  await flush();
  const before = embedded.sent.length;
  await card.fit({ max_width: 300 });
  assert.equal(embedded.sent.length, before, "no move for an embed");
  // no placement (a page that holds none): no move either
  let lone = null;
  const unplaced = rig({ x: "X" }, { X: { mount: (c) => void (lone = c) } });
  await unplaced.r.mount("x", new El("div"), { name: "x" });
  const n = unplaced.sent.length;
  await lone.fit();
  assert.equal(unplaced.sent.length, n);
});

test("page_gl_takes_the_cells_gl_source", async () => {
  const parts = [];
  const { r } = rig({ g: "G" }, { G: { mount: (c) => c.page.gl(c, "scene.add(1);") } }, { gl: (c, part) => (parts.push([c.id, part]), () => parts.push(["gone", ""])) });
  await r.mount("g", new El("div"), { name: "g" });
  assert.deepEqual(parts, [["g", "scene.add(1);"]], "the source goes to the page's shared scene as is");
  r.unmount("g");
  assert.deepEqual(parts[1], ["gone", ""], "the part leaves with the renderer");
});

test("an_embeds_way_out_takes_gone_as_unmount_does", async () => {
  // a column of the column view is an embed: when its cell was deleted it is taken down gone, so
  // its view asks nothing more of the agent (a file view sends no `unwatch_path`); else not gone
  const seen = [];
  const { r } = rig({ card: "D" }, { D: { mount: (c) => void seen.push(c) } });
  const kept = r.embed("card", new El("div"));
  const deleted = r.embed("card", new El("div"));
  await flush();
  await flush();
  assert.equal(seen.length, 2, "both embeds mounted");
  kept();
  deleted(true);
  assert.deepEqual(seen.map((c) => c.agent.gone()), [false, true], "the way out says whether the agent went");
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
    A: { mount: (c) => void c.page.mount("b", new El("div")) },
    B: { mount: (c) => void c.page.mount("a", inner) },
  });
  const inner = new El("div");
  const err = console.error;
  const said = [];
  console.error = (...a) => void said.push(a.join(" "));
  try {
    await r.mount("a", new El("div"), { name: "a" });
    for (let i = 0; i < 6; i++) await flush();
  } finally {
    console.error = err;
  }
  assert.equal(inner.shadowRoot.find("name-only")?.textContent, "a is already shown above this card (an embed loop)");
  assert.equal(sent.filter(([, p]) => p["type"] === "renderer").length, 2, "a and b asked once each, the looped a never");
  assert.equal(r.keys().length, 3, "the frame, b's card and the refused card");
  assert.match(String(said[0]), /embed loop/);
});

test("page_keep_holds_one_value_per_agent_over_unmount_and_reconnect_ends_with_the_frame", async () => {
  const seen = [];
  const { r } = rig({ chat_1: "C" }, { C: { mount: (c) => void seen.push(c) } });
  const host = new El("div");
  await r.mount("chat_1", host, { name: "c" });
  const first = seen[0].page.keep(() => ({ queued: ["M2"] }));
  assert.equal(seen[0].page.keep(() => ({ queued: [] })), first, "the same value while mounted");
  r.unmount("chat_1");
  await r.mount("chat_1", host, { name: "c" });
  assert.equal(seen[1].page.keep(() => ({ queued: [] })), first, "and after the frame went and mounted again");
  r.unmount("chat_1", true);
  await r.mount("chat_1", host, { name: "c" });
  assert.notEqual(seen[2].page.keep(() => ({ queued: [] })), first, "an agent the canvas dropped starts anew");
  let back = 0;
  const off = seen[2].page.onReconnect(() => void back++);
  assert.equal(typeof off, "function");
});

// #1327: an agent shown as a guest (no cell of this canvas) keeps its value too; a card does not
test("page_keep_holds_a_guests_value_over_a_switch_away_and_back", async () => {
  const seen = [];
  const { r } = rig({ chat_1: "C" }, { C: { mount: (c) => void seen.push(c) } });
  const host = new El("div");
  const make = () => ({ draft: "" });
  await r.mount("chat_1", host, { name: "c" }, "guest:chat_1");
  const kept = seen[0].page.keep(make);
  r.unmount("guest:chat_1");
  await r.mount("chat_1", host, { name: "c" }, "guest:chat_1");
  assert.equal(seen[1].page.keep(make), kept);
  r.embed("chat_1", new El("div"));
  await flush();
  assert.notEqual(seen[2].page.keep(make), kept, "a card's own");
  r.unmount("guest:chat_1", true);
  await r.mount("chat_1", host, { name: "c" }, "guest:chat_1");
  assert.notEqual(seen[3].page.keep(make), kept, "its agent went");
});

// #1327 (#339): the kernel tells an agent's parent that it went; a card of it says so at once
test("a_card_of_a_deleted_agent_says_deleted_and_its_view_is_taken_down", async () => {
  let down = null;
  const { r, watching, emit } = rig({ panel: "P" }, { P: { mount: (c) => () => void (down = c.agent.gone()) } }, { parent: "holder" });
  const card = new El("div");
  r.embed("panel", card);
  for (let i = 0; i < 4; i++) await flush();
  assert.deepEqual(watching, ["holder"]);
  emit("holder", { type: "agent_deleted", id: "other", meta: null });
  assert.equal(down, null, "another agent went");
  emit("holder", { type: "agent_deleted", id: "panel", meta: null });
  assert.equal(down, true, "its view is down, and knows its agent went");
  assert.equal(card.shadowRoot.find("name-only")?.textContent, "panel");
  assert.equal(card.shadowRoot.find("refused-why")?.textContent, "deleted");
  assert.deepEqual(watching, [], "it watches nothing more");
});

// #1327: the reads of a view are cut when the socket closes under them
test("a_view_whose_read_the_socket_cut_is_drawn_when_the_socket_is_back", async () => {
  const page = fakePage(), cut = { error: "the page's socket closed", reason: "transport_error" };
  const mounts = [], left = { renderer: 1, reflect: 2 };
  const { r } = rig({ p: "A" }, { A: { mount: (c) => void mounts.push(c.reflect.id) } }, {
    onReconnect: page.onReconnect,
    cut: (read) => (left[read]-- > 0 ? cut : null),
  });
  const host = new El("div");
  await r.mount("p", host, { name: "panel" });
  assert.equal(host.shadowRoot.find("refused-why")?.textContent, cut.error);
  page.reconnect(); // this time the agent's own reflect is cut
  for (let i = 0; i < 4; i++) await flush();
  assert.deepEqual(mounts, [], "a view is not handed a cut read");
  page.reconnect();
  for (let i = 0; i < 4; i++) await flush();
  assert.deepEqual([mounts, page.listening()], [["p"], 0], "drawn once, and it waits for nothing more");
});

// #1251: a read the socket cut is read again when the socket is back, and is no refusal: the
// page writes no error line for it (a refused renderer does get its line)
test("a_renderer_read_the_socket_cut_writes_no_error_line", async () => {
  const page = fakePage(), cut = { error: "the page's socket closed", reason: "transport_error" };
  let left = 1;
  const { r } = rig({ p: "A" }, { A: { mount: () => {} } }, {
    onReconnect: page.onReconnect,
    cut: (read) => (read === "renderer" && left-- > 0 ? cut : null),
    refuse: { secret: "no agent 'secret'" },
  });
  const err = console.error;
  const said = [];
  console.error = (...a) => void said.push(a.join(" "));
  const host = new El("div");
  try {
    await r.mount("p", host, { name: "panel" });
    assert.equal(host.shadowRoot.find("refused-why")?.textContent, cut.error, "the frame says the cut until the socket is back");
    assert.deepEqual(said, [], "a cut read is not an error of the page");
    await r.mount("secret", new El("div"), { name: "secret" });
  } finally {
    console.error = err;
  }
  assert.deepEqual(said, ["[renderer] secret: no agent 'secret'"], "a refusal is");
});

// #1312: the mounted agents list answers every frame's `ctx.page.face`
test("page_face_is_the_mounted_lists_answer_null_with_no_list_and_unknown_while_the_host_waits_for_one", async () => {
  const seen = {};
  const { r } = rig({ chat_1: "C", list_1: "L" }, { C: { mount: (c) => void (seen.chat = c) }, L: { mount: (c) => void (seen.list = c) } });
  await r.mount("chat_1", new El("div"), { name: "c" });
  const face = (id) => seen.chat.page.face(id);
  assert.equal(face("a"), null, "a host that says nothing has no list");
  r.awaitList();
  assert.equal(face("a"), undefined, "the host's list comes: not known yet");
  r.noList();
  assert.equal(face("a"), null, "it has none after all");
  r.awaitList();
  await r.mount("list_1", new El("div"), { name: "l" });
  seen.list.page.faces((id) => (id === "a" ? "<i></i>" : id === "b" ? null : undefined));
  assert.deepEqual([face("a"), face("b"), face("c")], ["<i></i>", null, undefined], "the list's own answer, as it gives it");
  r.noList();
  assert.equal(face("a"), "<i></i>", "a list that answers is not taken away");
  r.awaitList();
  r.unmount("list_1");
  assert.equal(face("a"), undefined, "the list's frame went and the host waits for it: not known");
});
