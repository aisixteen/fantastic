import { test } from "node:test";
import assert from "node:assert/strict";
import { RequestVM, clock, credLabel, isWrite, mount, requestShape, statusClass } from "../../../../lib/rust/crates/bundles/fantastic-web/src/request_renderer.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE WEB HOST'S VIEW-MODEL (#1100): the host's plain reflect (the outbound allowlist, a credential
// ref per host, the recent requests), read again on `request_served`. No DOM for the view-model.

const REFLECT = {
  request_allow: ["a.test", "b.test"],
  request_credentials: { "a.test": "creds/a" },
  recent_requests: [
    { method: "GET", host: "a.test", status: 200, at: new Date(2020, 0, 1, 3, 4, 5).getTime() / 1000 },
    { method: "post", host: "b.test", status: null, at: new Date(2020, 0, 1, 13, 14, 15).getTime() / 1000 },
  ],
};

const make = (replies = { reflect: REFLECT }) => {
  const kernel = fakeKernel({ replies });
  return { kernel, vm: new RequestVM({ agent: fakeAgent(kernel, "w") }) };
};

test("the pure rules: writes, status class, credential label, clock", () => {
  assert.equal(isWrite("get"), false);
  assert.equal(isWrite("HEAD"), false);
  assert.equal(isWrite("POST"), true);
  assert.equal(isWrite("delete"), true);
  assert.equal(statusClass(200), "ok");
  assert.equal(statusClass(404), "err");
  assert.equal(statusClass(null), "err");
  assert.equal(credLabel("creds/x"), "creds/x");
  assert.equal(credLabel(null), "none");
  assert.equal(credLabel(""), "none");
  assert.equal(clock(new Date(2020, 0, 1, 3, 4, 5).getTime() / 1000), "03:04:05");
});

test("the allowlist, a credential per host, and the recent requests", async () => {
  const { kernel, vm } = make();
  assert.equal(vm.shown.value, null);
  await flush();
  assert.deepEqual(kernel.sent("w"), [{ type: "reflect" }]);
  assert.deepEqual(vm.shown.value, {
    allow: ["a.test", "b.test"],
    creds: [
      { host: "a.test", label: "creds/a" },
      { host: "b.test", label: "none" },
    ],
    recent: [
      { method: "GET", write: false, host: "a.test", status: "200", statusClass: "ok", at: "03:04:05" },
      { method: "post", write: true, host: "b.test", status: "failed", statusClass: "err", at: "13:14:15" },
    ],
  });
});

test("an error or a non-object reply is no reading and leaves the last one", async () => {
  assert.equal(requestShape({ error: "no" }), null);
  assert.equal(requestShape("x"), null);
  assert.deepEqual(requestShape({}), { allow: [], creds: [], recent: [] });
  let reply = REFLECT;
  const { vm } = make({ reflect: () => reply });
  await flush();
  reply = { error: "gone" };
  await vm.read();
  assert.equal(vm.shown.value.allow.length, 2);
});

test("request_served reads again; other events read nothing; overlapping reads: the newest lands", async () => {
  const { kernel, vm } = make({});
  kernel.emit("w", { type: "request_served" });
  kernel.emit("w", { type: "boot" });
  assert.equal(kernel.sent("w", "reflect").length, 2);
  kernel.resolve("reflect", { request_allow: ["old"] });
  kernel.resolve("reflect", { request_allow: ["new"] });
  await flush();
  assert.deepEqual(vm.shown.value.allow, ["new"]);
  vm.dispose();
  assert.equal(kernel.watching("w"), 0);
});

class El {
  children = [];
  className = "";
  textContent = "";
  id = "";
  listeners = {};
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  append(...cs) {
    this.children.push(...cs);
  }
  replaceChildren(...cs) {
    this.children = cs;
  }
  remove() {}
  addEventListener(t, fn) {
    this.listeners[t] = fn;
  }
}
const ids = (el, out = {}) => {
  if (el.id) out[el.id] = el;
  for (const c of el.children ?? []) ids(c, out);
  return out;
};

test("mount draws the parts by their ids; Refresh reads again; unmounting ends the watch", async () => {
  const kernel = fakeKernel({ replies: { reflect: REFLECT } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, agent: fakeAgent(kernel, "w") });
    await flush();
    const parts = ids(body);
    assert.deepEqual(parts.allow.children.map((c) => c.textContent), ["a.test", "b.test"]);
    assert.equal(parts.creds.children.length, 2);
    assert.equal(parts.recent.children.length, 2);
    parts.refresh.listeners.click();
    await flush();
    assert.equal(kernel.sent("w", "reflect").length, 2);
    unmount();
    assert.equal(kernel.watching("w"), 0);
  } finally {
    delete globalThis.document;
  }
});

test("the page's socket came back: the host's reflect is read again", async () => {
  const kernel = fakeKernel({ replies: { reflect: {} } });
  const page = fakePage();
  const vm = new RequestVM({ agent: fakeAgent(kernel, "w"), page });
  await flush();
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("w", "reflect").length, 2);
  vm.dispose();
  assert.equal(page.listening(), 0);
});
