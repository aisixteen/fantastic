import { test } from "node:test";
import assert from "node:assert/strict";
import { Renderers } from "../src/client/renderers.ts";
import type { Calls, OpenTarget, PageServices, RendererCtx } from "../src/client/renderers.ts";
import { agentUrl } from "../src/client/agent_page.ts";
import { Bus } from "../src/client/bus.ts";

// OPENING (B1): `ctx.page.open(id | {path})` goes to the mounter that mounted the frame
// (`ctx.page.mount(id, el, {open})`); a mount with no `open` passes it up to the next
// mounter; past the last, to the page host. A page opens on ANY agent with a renderer:
// the source comes from the nearest ancestor that answers `renderer {id}`, else the agent.

class Root {
  children: unknown[] = [];
  replaceChildren(...c: unknown[]): void {
    this.children = c;
  }
}
class El {
  className = "";
  textContent = "";
  style: Record<string, string> = {};
  shadowRoot: Root | null = null;
  attachShadow(): Root {
    this.shadowRoot = new Root();
    return this.shadowRoot;
  }
}
(globalThis as unknown as { document: unknown }).document = { createElement: () => new El() };
const el = (): HTMLElement => new El() as unknown as HTMLElement;
const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

function rig(modules: Record<string, (ctx: RendererCtx) => void>, open?: (t: OpenTarget) => void) {
  const calls: Calls = {
    call: async (_t, p) => ({ id: p["id"], source: String(p["id"]) }),
    reflect: async (t) => ({ id: t }),
    watch: () => () => {},
    answer: async () => ({}),
    status: async () => ({}),
    schedules: async () => ({}),
  };
  const services: PageServices = { terminal: () => () => {}, gl: () => () => {}, files: () => () => {}, preview: () => () => {}, onReconnect: () => () => {}, skin: "" };
  return new Renderers({ calls, bus: new Bus("p", { channel: () => null }), canvas: "p", services, load: async (src) => ({ mount: modules[src]! }), ...(open !== undefined ? { open } : {}) });
}

test("an_open_with_no_mounter_goes_to_the_page_host", async () => {
  const got: OpenTarget[] = [];
  let ctx!: RendererCtx;
  const r = rig({ a: (c) => void (ctx = c) }, (t) => void got.push(t));
  await r.mount("a", el(), { name: "a" });
  ctx.page.open("b");
  ctx.page.open({ path: "src/x.rs" });
  assert.deepEqual(got, ["b", { path: "src/x.rs" }]);
});

test("a_page_host_with_no_open_refuses_and_a_bad_target_is_a_type_error", async () => {
  let ctx!: RendererCtx;
  const r = rig({ a: (c) => void (ctx = c) });
  await r.mount("a", el(), { name: "a" });
  assert.throws(() => ctx.page.open("b"), /opens nothing/);
  for (const bad of ["", {}, { path: "" }, { path: 3 }, null, 7]) {
    assert.throws(() => ctx.page.open(bad as unknown as string), TypeError, JSON.stringify(bad));
  }
});

test("a_mounter_takes_its_childrens_opens_and_a_mount_with_no_open_passes_them_up", async () => {
  const host: OpenTarget[] = [];
  const outer: OpenTarget[] = [];
  const inner: OpenTarget[] = [];
  const ctxs: Record<string, RendererCtx> = {};
  const r = rig(
    {
      // the page's frame `top` mounts `mid` as the mounter; `mid` mounts `leaf` with no
      // open, and `deep` with its own
      top: (c) => {
        ctxs["top"] = c;
        c.page.mount("mid", el(), { open: (t) => void outer.push(t) });
      },
      mid: (c) => {
        ctxs["mid"] = c;
        c.page.mount("leaf", el());
        c.page.mount("deep", el(), { open: (t) => void inner.push(t) });
      },
      leaf: (c) => void (ctxs["leaf"] = c),
      deep: (c) => void (ctxs["deep"] = c),
    },
    (t) => void host.push(t),
  );
  await r.mount("top", el(), { name: "top" });
  for (let i = 0; i < 8; i++) await flush();
  ctxs["leaf"]!.page.open("x");
  ctxs["mid"]!.page.open("y");
  ctxs["deep"]!.page.open("z");
  ctxs["top"]!.page.open("w");
  assert.deepEqual(outer, ["x", "y"], "leaf has no mounter of its own: it comes to the mounter above; mid is mounted with open");
  assert.deepEqual(inner, ["z"], "deep goes to its own mounter");
  assert.deepEqual(host, ["w"], "the frame the page mounted opens through the page host");
});

test("the_page_url_is_the_pages_own_with_the_agent_in_the_query", () => {
  assert.equal(agentUrl({ pathname: "/canvas_page/file/index.html" }, "chat_1"), "/canvas_page/file/index.html?canvas=chat_1");
  assert.equal(agentUrl({ pathname: "/p" }, "a b"), "/p?canvas=a%20b");
});
