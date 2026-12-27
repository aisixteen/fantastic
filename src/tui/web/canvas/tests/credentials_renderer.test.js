import { test } from "node:test";
import assert from "node:assert/strict";
import { CredentialsVM, credentialRows, credentialsState, mount } from "../../../../lib/rust/crates/bundles/fantastic-credential-store/src/credentials_renderer.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE CREDENTIAL STORE'S VIEW-MODEL (#1100): ref names, hosts and field names from `list`, read
// again on `stored` / `forgotten`. Never a value, never a `get`. No DOM.

class El {
  children = [];
  className = "";
  textContent = "";
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  append(...cs) {
    this.children.push(...cs);
  }
  replaceChildren() {
    this.children = [];
  }
  remove() {}
  addEventListener() {}
}

const LIST = {
  refs: [
    { ref: "svc/a", host: "a.test", fields: { token: "SECRET-1", user: "SECRET-2" } },
    { ref: "svc/b", fields: ["key"] },
  ],
};

const make = (replies) => {
  const kernel = fakeKernel({ replies });
  const vm = new CredentialsVM({ agent: fakeAgent(kernel, "c1") });
  return { kernel, vm };
};

test("the refs shown: name, host, and the NAMES of the fields; no value reaches a row", async () => {
  const { kernel, vm } = make({ list: LIST });
  await flush();
  assert.deepEqual(kernel.sent("c1"), [{ type: "list" }]);
  assert.deepEqual(vm.rows.value, [
    { kind: "head", text: "REFS" },
    { kind: "line", text: "svc/a  host a.test", depth: 1 },
    { kind: "dim", text: "fields: token, user", depth: 2 },
    { kind: "line", text: "svc/b  host -", depth: 1 },
    { kind: "dim", text: "fields: key", depth: 2 },
  ]);
  assert.ok(!JSON.stringify(vm.rows.value).includes("SECRET"));
});

test("an empty store says so; a refusal is shown first", () => {
  assert.deepEqual(credentialRows(credentialsState({ refs: [] })), [
    { kind: "head", text: "REFS" },
    { kind: "dim", text: "no refs", depth: 1 },
  ]);
  assert.deepEqual(credentialRows(credentialsState({ error: "denied", message: "no line" }))[0], { kind: "err", text: "refused: denied: no line" });
});

test("stored and forgotten read it again; another event reads nothing; no call is ever a get", async () => {
  const { kernel, vm } = make({ list: LIST });
  await flush();
  kernel.emit("c1", { type: "stored", ref: "svc/c" });
  kernel.emit("c1", { type: "forgotten", ref: "svc/c" });
  kernel.emit("c1", { type: "boot" });
  await flush();
  assert.deepEqual(kernel.sent("c1").map((p) => p.type), ["list", "list", "list"]);
  await vm.read();
  assert.equal(kernel.sent("c1", "get").length, 0);
});

// #1251: a ref stored or forgotten while the socket was down, or whose event the server dropped
test("the page's socket came back: list is read again", async () => {
  const kernel = fakeKernel({ replies: { list: LIST } });
  const page = fakePage();
  const vm = new CredentialsVM({ agent: fakeAgent(kernel, "c1"), page });
  await flush();
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("c1", "list").length, 2);
  assert.equal(kernel.sent("c1", "get").length, 0);
  vm.dispose();
  assert.equal(page.listening(), 0);
});

test("overlapping reads: only the newest lands; a read after dispose changes nothing", async () => {
  const { kernel, vm } = make({});
  const second = vm.read();
  kernel.resolve("list", { refs: [{ ref: "old" }] });
  kernel.resolve("list", { refs: [{ ref: "new" }] });
  await second;
  await flush();
  assert.equal(vm.rows.value[1].text, "new  host -");
  const late = vm.read();
  vm.dispose();
  assert.equal(kernel.watching("c1"), 0);
  kernel.resolve("list", { refs: [] });
  await late;
  assert.equal(vm.rows.value[1].text, "new  host -");
});

test("a failed read is shown as a refusal", async () => {
  const kernel = fakeKernel({ replies: { list: () => Promise.reject(new Error("down")) } });
  const vm = new CredentialsVM({ agent: fakeAgent(kernel, "c1") });
  await flush();
  assert.equal(vm.rows.value[0].text, "refused: down");
});

test("mount draws the rows and unmounting stops the live reads", async () => {
  const kernel = fakeKernel({ replies: { list: LIST } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, agent: fakeAgent(kernel, "c1") });
    await flush();
    const view = body.children[0].children[2];
    assert.equal(view.children[1].textContent, "  svc/a  host a.test");
    unmount();
    assert.equal(kernel.watching("c1"), 0);
  } finally {
    delete globalThis.document;
  }
});
