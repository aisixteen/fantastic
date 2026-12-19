import { test } from "node:test";
import assert from "node:assert/strict";
import { HomeVM, ago, esc, homeShape, mount } from "../../../../lib/rust/crates/bundles/fantastic-user-home-store/src/home_renderer.js";
import { fakeAgent, fakeClock, fakeKernel, flush } from "./testkit.js";

// THE HOME'S VIEW-MODEL (#1100): the reflect only (its own `list`), no events. Values are escaped
// as HTML text; the clock is injected. No DOM for the view-model.

const LIST = {
  here: { path: "/h/<x>", register_home_folder: true, name: "", guid: "g-1", stored: true, folder: "f1" },
  locations: [
    { folder: "f1", path: "/h/a", here: true, exists: true, last_seen: 9_700, canvas: "http://c/?a=1&b=2" },
    { folder: "f2", path: "/h/b", here: false, exists: false, last_seen: 0 },
  ],
  keys: [{ ref: "svc/k", host: "h:1", store: "page" }],
  saved: ["setup-a"],
  home: "/home/x",
};

const make = (replies = { list: LIST }) => {
  const kernel = fakeKernel({ replies });
  const vm = new HomeVM({ agent: fakeAgent(kernel, "home"), clock: fakeClock(10_000_000) });
  return { kernel, vm };
};

test("the home read once through its own list; locations, keys and set-ups shaped and escaped", async () => {
  const { kernel, vm } = make();
  assert.equal(vm.shown.value, null);
  await flush();
  assert.deepEqual(kernel.sent("home"), [{ type: "list" }]);
  const s = vm.shown.value;
  assert.equal(s.here, '<span class="grow"><code>/h/&lt;x&gt;</code></span><span class="dim">registered in home</span>');
  assert.equal(s.name, "g-1");
  assert.equal(s.folder, "folder: fantastics/f1");
  assert.equal(
    s.locs,
    '<div class="row"><span class="grow"><b>f1</b> <span class="here">· this one</span><br><code class="dim">/h/a</code><br><a href="http://c/?a=1&amp;b=2" target="_blank" rel="noopener">canvas</a></span><span class="dim">5 min ago</span></div>' +
      '<div class="row"><span class="grow"><b>f2</b> <br><code class="dim">/h/b</code> <span class="err">· gone</span></span><span class="dim"></span></div>',
  );
  assert.equal(s.keys, '<div class="row"><code class="grow">svc/k</code><span class="dim">h:1 · page</span></div>');
  assert.equal(s.tpls, '<div class="row"><code class="grow">setup-a</code></div>');
  assert.equal(s.home, "kept in /home/x");
});

test("empty lists say none; an unregistered fantastic says so", () => {
  const s = homeShape({ here: { path: "p", stored: false }, locations: [], keys: [], saved: [], home: "h" }, 0);
  assert.equal(s.locs, '<div class="empty">none stored</div>');
  assert.equal(s.keys, '<div class="empty">none stored</div>');
  assert.equal(s.tpls, '<div class="empty">none saved</div>');
  assert.equal(s.folder, "not registered");
  assert.equal(s.name, "");
});

test("a refusal shows its text and keeps what was shown; a later good reply clears it", async () => {
  let reply = LIST;
  const { vm } = make({ list: () => reply });
  await flush();
  reply = { error: "no line" };
  await vm.read();
  assert.equal(vm.error.value, "no line");
  assert.equal(vm.shown.value.home, "kept in /home/x");
  reply = LIST;
  await vm.read();
  assert.equal(vm.error.value, "");
});

test("time reads as the clock gave it; the escape covers the four marks", () => {
  assert.equal(ago(0, 100), "");
  assert.equal(ago(95, 100), "just now");
  assert.equal(ago(10_000 - 7_200, 10_000), "2 h ago");
  assert.equal(ago(10_000 - 259_200, 10_000), "3 d ago");
  assert.equal(esc('<a href="x">&'), "&lt;a href=&quot;x&quot;&gt;&amp;");
});

test("a reply after dispose changes nothing", async () => {
  const { kernel, vm } = make({});
  vm.dispose();
  kernel.resolve("list", LIST);
  await flush();
  assert.equal(vm.shown.value, null);
});

test("mount draws the parts, stops keys, and unmounting removes the key listener", async () => {
  const kernel = fakeKernel({ replies: { list: LIST } });
  const parts = Object.fromEntries(["here", "name", "folder", "locs", "keys", "tpls", "home", "err"].map((id) => [id, { innerHTML: "", textContent: "" }]));
  const listeners = {};
  const body = {
    querySelector: (sel) => parts[sel.slice(1)],
    addEventListener: (t, fn) => (listeners[t] = fn),
    removeEventListener: (t) => delete listeners[t],
  };
  globalThis.document = { createElement: () => ({ remove() {} }) };
  try {
    const unmount = mount({ root: { appendChild() {} }, body, agent: fakeAgent(kernel, "home") });
    await flush();
    assert.equal(parts.name.textContent, "g-1");
    assert.equal(parts.home.textContent, "kept in /home/x");
    let stopped = false;
    listeners.keydown({ stopPropagation: () => (stopped = true) });
    assert.ok(stopped);
    unmount();
    assert.equal(listeners.keydown, undefined);
  } finally {
    delete globalThis.document;
  }
});
