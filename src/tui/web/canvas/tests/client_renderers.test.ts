import { test } from "node:test";
import assert from "node:assert/strict";
import { Renderers } from "../src/client/renderers.ts";
import type { Calls, PageServices, RendererCtx } from "../src/client/renderers.ts";
import { Bus } from "../src/client/bus.ts";

// THE RENDERER MOUNT (waves §1.5): the renderer gets a shadow root on the frame body and
// its ctx; a `redraw` swaps the module in place (the old unmount runs, the root stays);
// no renderer shows the agent's name; `ctx.agent.call` is web_call on the agent.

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
class El {
  readonly tagName: string;
  className = "";
  textContent = "";
  children: El[] = [];
  shadowRoot: Root | null = null;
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

function rig(sources: Record<string, string | null>, modules: Record<string, { mount: (ctx: RendererCtx) => unknown }>) {
  const sent: Array<[string, Record<string, unknown>]> = [];
  const watching: string[] = [];
  const calls: Calls = {
    call: async (target, payload) => {
      sent.push([target, payload]);
      if (payload["type"] === "renderer") return { id: payload["id"], source: sources[String(payload["id"])] ?? null };
      return { ok: true };
    },
    watch: (src) => {
      watching.push(src);
      return () => watching.splice(watching.indexOf(src), 1);
    },
  };
  const services: PageServices = {
    terminal: () => () => {},
    gl: () => () => {},
    files: () => () => {},
    preview: () => () => {},
    skin: ":root{}",
  };
  const r = new Renderers({ calls, bus: new Bus("canvas_root", { channel: () => null }), canvas: "canvas_root", services, load: async (src) => modules[src]! });
  return { r, sent, watching };
}

test("mount_gets_a_shadow_root_and_ctx", async () => {
  let seen: RendererCtx | null = null;
  const { r, sent } = rig({ panel_1: "A" }, { A: { mount: (ctx) => void (seen = ctx) } });
  const host = new El("div");
  await r.mount("panel_1", host as unknown as HTMLElement, { name: "panel" });
  assert.deepEqual(sent[0], ["canvas_root", { type: "renderer", id: "panel_1" }], "the source is the canvas's `renderer` answer");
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
  const { r, sent } = rig({ q: null }, {});
  const known = new El("div");
  await r.mount("x", known as unknown as HTMLElement, { name: "my agent", hasRenderer: false });
  assert.equal(sent.length, 0, "known to have none: nothing is asked");
  assert.equal(known.shadowRoot!.find("name-only")?.textContent, "my agent");
  const asked = new El("div");
  await r.mount("q", asked as unknown as HTMLElement, { name: "q agent" });
  assert.equal(asked.shadowRoot!.find("name-only")?.textContent, "q agent", "source null: the name");
});

test("agent_call_wraps_web_call", async () => {
  let ctx: RendererCtx | null = null;
  const { r, sent } = rig({ term_1: "T" }, { T: { mount: (c) => void (ctx = c) } });
  await r.mount("term_1", new El("div") as unknown as HTMLElement, { name: "t" });
  const out = await (ctx as unknown as RendererCtx).agent.call({ type: "status" });
  assert.deepEqual(sent[sent.length - 1], ["term_1", { type: "status" }], "to the renderer's own agent; the socket makes it web_call");
  assert.deepEqual(out, { ok: true });
  // unmounted: the root is emptied and the renderer's ears end
  r.unmount("term_1");
  await flush();
  assert.deepEqual(r.keys(), []);
});
