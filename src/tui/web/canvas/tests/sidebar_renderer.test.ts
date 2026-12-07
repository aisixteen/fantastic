import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE SIDEBAR RENDERER (#871): it mounts each child its `reflect` names as `parts`, in that order,
// each in a part of its own, and takes them all down with it.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-sidebar/src/sidebar_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

class El {
  children: El[] = [];
  attrs: Record<string, string> = {};
  className = "";
  textContent = "";
  appendChild(c: El): El {
    this.children.push(c);
    return c;
  }
  setAttribute(k: string, v: string): void {
    this.attrs[k] = v;
  }
  handlers: Record<string, () => void> = {};
  addEventListener(ev: string, fn: () => void): void {
    this.handlers[ev] = fn;
  }
}
const named = (el: El, cls: string): El => el.children.find((c) => c.className === cls)!;

test("the parts are mounted in the order the sidebar names them, and unmounted with it", () => {
  const ctx = vm.createContext({ document: { createElement: () => new El() } });
  vm.runInContext(`${src}\nthis.mount = mount;`, ctx);
  const mount = (ctx as unknown as { mount(c: unknown): () => void }).mount;
  const mounted: Array<{ id: string; el: El }> = [];
  const off: string[] = [];
  const body = new El();
  const root = new El();
  const unmount = mount({
    root,
    body,
    reflect: { parts: ["kernels", "agents"] },
    page: { skin: "", mount: (id: string, el: El) => (mounted.push({ id, el }), () => off.push(id)) },
  });
  assert.deepEqual(mounted.map((m) => m.id), ["kernels", "agents"]);
  assert.deepEqual(mounted.map((m) => m.el.attrs["data-agent"]), ["kernels", "agents"]);
  const row = body.children[0]!;
  assert.equal(row.children.length, 2, "one part per child, side by side in one row");
  assert.deepEqual(row.children.map((p) => named(p, "slot")), mounted.map((m) => m.el), "each child draws in the slot of its part");
  unmount();
  assert.deepEqual(off, ["kernels", "agents"]);
});

test("a reflect with no parts draws an empty column", () => {
  const ctx = vm.createContext({ document: { createElement: () => new El() } });
  vm.runInContext(`${src}\nthis.mount = mount;`, ctx);
  const mount = (ctx as unknown as { mount(c: unknown): () => void }).mount;
  const body = new El();
  mount({ root: new El(), body, reflect: {}, page: { mount: () => assert.fail("nothing to mount") } })();
  assert.equal(body.children[0]!.children.length, 0);
});

test("each part has its own show/hide control; one part's control leaves the other as it was", () => {
  const ctx = vm.createContext({ document: { createElement: () => new El() } });
  vm.runInContext(`${src}\nthis.mount = mount;`, ctx);
  const mount = (ctx as unknown as { mount(c: unknown): () => void }).mount;
  const body = new El();
  mount({ root: new El(), body, reflect: { parts: ["kernels", "agents"] }, page: { mount: () => () => {} } });
  const [kernels, agents] = body.children[0]!.children as [El, El];
  assert.deepEqual([kernels.attrs["data-open"], agents.attrs["data-open"]], ["true", "true"]);
  assert.equal(named(kernels, "tog").attrs["aria-label"], "Hide kernels");
  named(kernels, "tog").handlers["click"]!();
  assert.deepEqual([kernels.attrs["data-open"], agents.attrs["data-open"]], ["false", "true"]);
  assert.equal(named(kernels, "tog").attrs["aria-label"], "Show kernels");
  named(kernels, "tog").handlers["click"]!();
  assert.equal(kernels.attrs["data-open"], "true");
});
