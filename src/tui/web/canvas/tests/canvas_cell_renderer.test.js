import { test } from "node:test";
import assert from "node:assert/strict";
import { CanvasCellVM, mount } from "../../../bundles/fantastic-canvas/src/canvas_renderer.js";
import { fakeAgent, fakeKernel, flush } from "./testkit.js";

// A CANVAS SHOWN AS A CELL (#1100): its id until its `state` reply names it. No DOM for the
// view-model.

test("the id is the name until the state reply gives a display name", async () => {
  const kernel = fakeKernel();
  const vm = new CanvasCellVM({ agent: fakeAgent(kernel, "c2"), id: "c2" });
  assert.equal(vm.name.value, "c2");
  assert.deepEqual(kernel.sent("c2"), [{ type: "state" }]);
  kernel.resolve("state", { display_name: "Notes" });
  await flush();
  assert.equal(vm.name.value, "Notes");
});

test("a reply with no display name, or a failed one, keeps the id; one after dispose changes nothing", async () => {
  const k1 = fakeKernel({ replies: { state: { display_name: 5 } } });
  const v1 = new CanvasCellVM({ agent: fakeAgent(k1, "c2"), id: "c2" });
  await flush();
  assert.equal(v1.name.value, "c2");
  const k2 = fakeKernel({ replies: { state: () => Promise.reject(new Error("x")) } });
  const v2 = new CanvasCellVM({ agent: fakeAgent(k2, "c2"), id: "c2" });
  await flush();
  assert.equal(v2.name.value, "c2");
  const k3 = fakeKernel();
  const v3 = new CanvasCellVM({ agent: fakeAgent(k3, "c2"), id: "c2" });
  v3.dispose();
  k3.resolve("state", { display_name: "Late" });
  await flush();
  assert.equal(v3.name.value, "c2");
});

class El {
  children = [];
  className = "";
  textContent = "";
  href = "";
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
}

test("mount draws the name and a link to the canvas's own page; the name follows the reply", async () => {
  const kernel = fakeKernel({ replies: { state: { display_name: "Notes" } } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, id: "c 2", agent: fakeAgent(kernel, "c 2") });
    await flush();
    const [name, open] = body.children[0].children;
    assert.equal(name.textContent, "Notes");
    assert.equal(open.href, "index.html?canvas=c%202");
    assert.equal(open.textContent, "Open");
    unmount();
  } finally {
    delete globalThis.document;
  }
});
