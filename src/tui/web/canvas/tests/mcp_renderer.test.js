import { test } from "node:test";
import assert from "node:assert/strict";
import { McpVM, mcpShape } from "../../../../lib/rust/crates/bundles/fantastic-mcp-client/src/mcp_renderer.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE MCP CONNECTOR'S VIEW-MODEL (#1100): the agent's reflect shaped for the view, read again on
// `tools_listed`, and ⟳ as a `boot` on its own agent. No DOM.

const REFLECT = {
  url: "http://127.0.0.1:9/mcp",
  server: { name: "fake", version: "9" },
  verbs: { boot: "(re)list", reflect: "this", echo: "echo(text) -> text", add: "add(a, b) -> n" },
  skipped: [{ name: "bad tool", why: "not a verb name" }],
};

const make = (replies) => {
  const kernel = fakeKernel({ replies });
  const vm = new McpVM({ agent: fakeAgent(kernel, "m1"), id: "m1" });
  return { kernel, vm };
};

test("the connector shown: url, server, its tools (its own verbs left out), what was skipped", async () => {
  const { kernel, vm } = make({ reflect: REFLECT });
  await flush();
  assert.deepEqual(kernel.sent("m1"), [{ type: "reflect", tier: "oneliners" }]);
  assert.deepEqual(vm.shown.value, {
    url: "http://127.0.0.1:9/mcp",
    server: "fake 9",
    last_error: null,
    instructions: null,
    tools: [
      { name: "echo", sig: "echo(text) -> text" },
      { name: "add", sig: "add(a, b) -> n" },
    ],
    skipped: ["skipped bad tool: not a verb name"],
  });
});

test("a refusal, or no reply, is shown as the error", () => {
  assert.deepEqual(mcpShape({ error: "no agent m1" }, "m1"), { error: "no agent m1" });
  assert.deepEqual(mcpShape(null, "m1"), { error: "no reply" });
  assert.deepEqual(mcpShape({ error: "down", url: "u" }, "m1").last_error, null, "an error beside a url is the connector's, not the reply's");
});

test("⟳ boots its own agent and reads it again; a listing read again on tools_listed", async () => {
  const { kernel, vm } = make({ reflect: REFLECT, boot: { ok: true } });
  await flush();
  await vm.relist();
  await flush();
  assert.deepEqual(kernel.sent("m1").map((p) => p.type), ["reflect", "boot", "reflect"]);
  kernel.emit("m1", { type: "tools_listed" });
  kernel.emit("m1", { type: "other" });
  await flush();
  assert.equal(kernel.sent("m1", "reflect").length, 3);
});

test("a read that lands after the view went changes nothing; dispose ends the watch", async () => {
  const kernel = fakeKernel();
  const vm = new McpVM({ agent: fakeAgent(kernel, "m1"), id: "m1" });
  assert.equal(kernel.watching("m1"), 1);
  vm.dispose();
  assert.equal(kernel.watching("m1"), 0);
  kernel.resolve("reflect", REFLECT);
  await flush();
  assert.equal(vm.reply.value, null);
});

test("the page's socket came back: the agent's reflect is read again", async () => {
  const kernel = fakeKernel({ replies: { reflect: { tools: [] } } });
  const page = fakePage();
  const vm = new McpVM({ agent: fakeAgent(kernel, "m1"), id: "m1", page });
  await flush();
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("m1", "reflect").length, 2);
  vm.dispose();
  assert.equal(page.listening(), 0);
});

test("reads overlap: only the newest lands, an older reply that comes after it changes nothing", async () => {
  const kernel = fakeKernel();
  const vm = new McpVM({ agent: fakeAgent(kernel, "m1"), id: "m1" });
  void vm.read();
  // two reads held: the first (from the constructor) and the newest
  kernel.held[1].resolve({ url: "new", server: "s", tools: [] });
  await flush();
  kernel.held[0].resolve({ url: "old", server: "s", tools: [] });
  await flush();
  assert.equal(vm.reply.value.url, "new");
  vm.dispose();
});

test("a read that answers what is shown draws nothing anew: the view, ⟳ under the pointer included, stays", async () => {
  let reply = REFLECT;
  const kernel = fakeKernel({ replies: { reflect: () => structuredClone(reply) } });
  const page = fakePage();
  const vm = new McpVM({ agent: fakeAgent(kernel, "m1"), id: "m1", page });
  await flush();
  const shown = vm.shown.value;
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("m1", "reflect").length, 2);
  assert.equal(vm.shown.value, shown, "the same reply: the same view");
  reply = { ...REFLECT, last_error: "gone" };
  page.reconnect();
  await flush();
  assert.equal(vm.shown.value.last_error, "gone", "a changed reply is drawn");
  vm.dispose();
});
