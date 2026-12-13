import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE KERNEL LIST RENDERER (#871): its pure shaping (the agent's `kernels` -> rows).

const JS = fileURLToPath(new URL("../../../bundles/fantastic-kernels/src/kernels_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8");
const from = src.indexOf("// pure\n");
const to = src.indexOf("// end pure");
assert.ok(from >= 0 && to > from, "the renderer marks its pure block");
type Obj = Record<string, unknown>;
const ctx = vm.createContext({});
vm.runInContext(`${src.slice(from, to)}\nthis.api = { kernelRows };`, ctx);
const api = (ctx as { api: { kernelRows(list: unknown): Obj[] } }).api;
const plain = (v: unknown): Obj[] => JSON.parse(JSON.stringify(v)) as Obj[];

test("the rows: this kernel first and marked, then each connected kernel by short guid", () => {
  const rows = plain(api.kernelRows([{ guid: "99aabbccdd", via: "ws" }, { guid: "abcdef123456", name: "demo", here: true }, { guid: "" }, {}, null]));
  assert.equal(rows.length, 2, "a row with no guid is no kernel");
  assert.deepEqual([rows[0]!["here"], rows[0]!["mark"], rows[0]!["name"]], [true, "de", "demo"]);
  assert.deepEqual([rows[1]!["here"], rows[1]!["mark"], rows[1]!["name"], rows[1]!["guid"], rows[1]!["via"]], [false, "99", "99aabb", "99aabbccdd", "ws"]);
  assert.equal(plain(api.kernelRows([{ guid: "ab", name: "launch-week", here: true }]))[0]!["mark"], "lw", "a name of several words: its initials");
  assert.deepEqual(plain(api.kernelRows(undefined)), [], "no list: no rows");
});

// THE DECLARED VIEW, MOUNTED (#871): the module the bundle serves, in a fake DOM — one button per
// kernel, this kernel first; read again on `tree_changed`, so a kernel that stopped answering (gone
// from the agent's list) leaves the rail; a click on a connected kernel says `select_kernel`.
class El {
  children: El[] = [];
  attrs: Record<string, string> = {};
  dataset: Record<string, string> = {};
  className = "";
  type = "";
  handlers: Record<string, () => void> = {};
  private text = "";
  tag: string;
  constructor(tag: string) {
    this.tag = tag;
  }
  get textContent(): string {
    return this.text + this.children.map((c) => c.textContent).join("");
  }
  set textContent(v: string) {
    this.text = v;
    this.children = [];
  }
  appendChild(c: El): El {
    this.children.push(c);
    return c;
  }
  setAttribute(k: string, v: string): void {
    this.attrs[k] = v;
  }
  addEventListener(ev: string, fn: () => void): void {
    this.handlers[ev] = fn;
  }
}

function mounted(first: unknown[], later: unknown[][]) {
  const strip = new El("nav");
  const body = new El("div");
  Object.defineProperty(body, "innerHTML", {
    set(html: string) {
      assert.match(html, /id="strip"/, "the rail is the strip");
      body.children = [strip];
    },
  });
  const root = Object.assign(new El("root"), { getElementById: (id: string) => (id === "strip" ? strip : null) });
  const posts: Array<[string, Obj]> = [];
  let ear: ((ev: unknown) => void) | null = null;
  let off = 0;
  const reads = [...later];
  const ctx = vm.createContext({ document: { createElement: (t: string) => new El(t) } });
  vm.runInContext(`${src.replace(/^export function mount/m, "function mount")}\nthis.mount = mount;`, ctx);
  const mount = (ctx as unknown as { mount(c: unknown): () => void }).mount;
  const unmount = mount({
    id: "kernels",
    root,
    body,
    page: { skin: "" },
    reflect: { kernels: first },
    // each read answers the next list, or the last one again
    agent: { reflect: () => ({ kernels: reads.length > 1 ? reads.shift() : reads[0] }), on: (fn: (ev: unknown) => void) => ((ear = fn), () => off++) },
    // the module's objects are of its own realm: each post kept as plain data
    bus: { post: (topic: string, msg: Obj) => posts.push([topic, JSON.parse(JSON.stringify(msg)) as Obj]) },
  });
  const tiles = () => strip.children.map((b) => ({ part: b.dataset["part"], here: b.className.includes("here"), text: b.textContent, label: b.attrs["aria-label"] }));
  const fire = (ev: unknown) => ear!(ev);
  return { tiles, strip, posts, fire, unmount, offs: () => off };
}

const settle = () => new Promise<void>((r) => setImmediate(r));
const HERE = { guid: "abcdef123456", name: "demo", here: true };
const PEER = { guid: "99aabbccdd", via: "ws" };

test("the declared view: this kernel alone is one tile, marked, and says nothing when clicked", async () => {
  const v = mounted([HERE], [[HERE]]);
  await settle();
  assert.deepEqual(v.tiles(), [{ part: "kernel:here", here: true, text: "dedemo", label: "demo" }]);
  v.strip.children[0]!.handlers["click"]?.();
  assert.deepEqual(v.posts, [], "this kernel is no kernel to switch to");
});

test("the declared view: a connected kernel is a tile; once it stops answering a tree_changed drops it", async () => {
  const v = mounted([HERE, PEER], [[HERE, PEER], [HERE]]);
  await settle();
  assert.deepEqual(v.tiles().map((t) => [t.part, t.here]), [["kernel:here", true], ["kernel:99aabbccdd", false]]);
  assert.equal(v.tiles()[1]!.label, "Kernel 99aabb via ws");
  v.strip.children[1]!.handlers["click"]!();
  assert.deepEqual(v.posts, [["sidebar", { from: "kernels", type: "select_kernel", guid: "99aabbccdd" }]]);
  v.fire({ type: "status" });
  await settle();
  assert.equal(v.tiles().length, 2, "another event reads nothing again");
  v.fire({ type: "tree_changed" });
  await settle();
  assert.deepEqual(v.tiles().map((t) => t.part), ["kernel:here"], "the kernel that went away is gone from the rail");
  v.unmount();
  assert.equal(v.offs(), 1, "unmounted: it listens no more");
});

test("the declared view: a read with no list keeps the rail it has", async () => {
  const v = mounted([HERE, PEER], []);
  await settle();
  v.fire({ type: "tree_changed" });
  await settle();
  assert.equal(v.tiles().length, 2);
});
