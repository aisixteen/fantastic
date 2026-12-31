import { test } from "node:test";
import assert from "node:assert/strict";
import { addressOf, commandOf, mountWith, providerShape } from "../../../../lib/rust/crates/fantastic-ai/src/provider_renderer.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// A MODEL PROVIDER'S VIEW (#1461): where its requests go, its models, the key it names, its settings, what is missing.

const API = ["endpoint", "model"];
const SERVER = ["endpoint"];
const ENGINE = ["command", "tokenizer", "model"];
const REFLECT = {
  endpoint: "http://127.0.0.1:8080/v1",
  model: "small",
  context_window: 32768,
  max_tokens: 4096,
  temperature: 0,
  memory_store_id: "memory",
  credentials: { store: "keys", ref: "door" },
  capabilities: { small: { images: false }, seeing: { images: true, max_images: 4 } },
};
const NOTHING = { endpoint: null, model: null, credentials: null, capabilities: {}, context_window: 200000 };

test("a provider that is configured: its address, its models, the key's store and ref, its settings", () => {
  const s = providerShape(REFLECT, API);
  assert.deepEqual([s.endpoint, s.model, s.key, s.missing], ["http://127.0.0.1:8080/v1", "small", { store: "keys", ref: "door" }, []]);
  assert.deepEqual(s.models, [{ name: "small", images: false }, { name: "seeing", images: true }]);
  assert.deepEqual(s.settings.map((x) => [x.key, x.value]), [["context_window", "32,768 tokens"], ["max_tokens", "4,096 tokens"], ["temperature", "0"], ["memory_store_id", "memory"]]);
});

test("what is missing: the fields this backend needs and the record does not name", () => {
  assert.deepEqual(providerShape(NOTHING, API).missing, ["endpoint"]);
  assert.deepEqual(providerShape(NOTHING, [...API, "credentials"]).missing, ["endpoint", "credentials"]);
  assert.deepEqual(providerShape({ ...REFLECT, credentials: { store: "keys" } }, ["credentials"]).missing, ["credentials"], "a store with no ref names no key");
  assert.deepEqual(providerShape({ ...NOTHING, endpoint: " " }, SERVER).missing, ["endpoint"]);
  assert.deepEqual(providerShape({ ...NOTHING, command: [" "], tokenizer: null }, ENGINE).missing, ["command", "tokenizer"]);
  assert.deepEqual(providerShape({ ...REFLECT, model: null }, API).missing, []);
  assert.deepEqual(providerShape({ ...NOTHING, endpoint: "http://h" }, API).missing, [], "a chat names its own model");
});

test("a local engine: its command as it is typed, its tokenizer, and no key", () => {
  const s = providerShape({ ...NOTHING, command: ["/opt/engine", "--name", "two words", ""], tokenizer: "/m/tokenizer.json", model: "small", capabilities: { small: {} }, effort: "ignored" }, ENGINE);
  assert.deepEqual([s.command, s.tokenizer, s.keyed, s.missing], ['/opt/engine --name "two words" ""', "/m/tokenizer.json", false, []]);
  assert.equal(commandOf(null), "");
});

test("an address shows no name, password or query value", () => {
  assert.equal(addressOf("https://me:pw@host:1/v1?key=abc&v=2#x"), "https://host:1/v1?key=…&v=…#x");
  assert.equal(addressOf("https://host/a@b"), "https://host/a@b");
  assert.equal(addressOf(null), "");
});

test("the settings of a server's conversations and clocks", () => {
  const s = providerShape({ ...NOTHING, context_window: null, kv: { slots: 4, overflow: "evict", ttl: 1800 }, connect_timeout: 10, server_dialect: "vllm" }, SERVER);
  assert.deepEqual(s.settings.map((x) => x.value), ["vllm", "4 at once", "evict", "1,800 s", "10 s"]);
});

/** Provider `ai`, child of `p`, whose reflect the test changes in place, drawn. */
async function open(needs, reflect) {
  const now = { reflect };
  const kernel = fakeKernel({ replies: { reflect: () => now.reflect } });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  const d = drawn(mountWith(needs), { id: "ai", agent: fakeAgent(kernel, "ai"), page, reflect: { parent_id: "p" } });
  await flush();
  return { ...d, now, kernel, page, says: (part) => d.body.parts[part]?.textContent };
}

test("the view: configured, with its models and the key by its store and ref", () =>
  withDom(async () => {
    const v = await open(API, { ...REFLECT, credentials: { ...REFLECT.credentials, api_key: "made-up-value" } });
    assert.deepEqual(["view-title", "pill:state", "fact:endpoint", "fact:key", "fact:max_tokens"].map(v.says), ["small", "Configured", REFLECT.endpoint, "door in keys", "4,096 tokens"]);
    assert.deepEqual([v.says("model:small"), v.says("model:seeing")], ["small", "seeingsees images"]);
    assert.equal(v.says("section:missing"), undefined);
    assert.ok(!v.body.textContent.includes("made-up-value"), "only the store and the ref are drawn");
    v.unmount();
    assert.equal(v.kernel.watching("ai") + v.kernel.watching("p") + v.page.listening(), 0);
  }));

test("the view: empty, each missing thing is named; a server that names its own model says so", () =>
  withDom(async () => {
    const v = await open([...API, "credentials"], NOTHING);
    assert.equal(v.says("pill:state"), "Not configured");
    assert.deepEqual(Object.keys(v.body.parts).filter((p) => p.startsWith("fact:missing:")), ["fact:missing:endpoint", "fact:missing:credentials"]);
    assert.deepEqual([v.says("fact:missing:endpoint").startsWith("Not set. "), v.says("view-empty")], [true, "No model of its own: each chat names one."]);
    const s = await open(SERVER, { ...NOTHING, endpoint: "http://h" });
    assert.deepEqual([s.says("pill:state"), s.says("fact:key"), s.says("view-empty")], ["Configured", "none is named", "Its server names the model at the first request."]);
  }));

test("the view: a refusal in its place, and the record's change follows", () =>
  withDom(async () => {
    const v = await open(API, { error: "no line" });
    assert.equal(v.says("view-refused"), "This agent could not be read.no line");
    v.now.reflect = NOTHING;
    v.kernel.emit("p", { type: "agent_updated", id: "ai" });
    await flush();
    assert.equal(v.says("pill:state"), "Not configured");
    v.now.reflect = REFLECT;
    v.kernel.emit("p", { type: "agent_updated", id: "ai" });
    await flush();
    assert.deepEqual([v.says("pill:state"), v.says("view-title"), v.says("section:missing")], ["Configured", "small", undefined]);
    v.now.reflect = { ...REFLECT, capabilities: { chosen: {} } };
    v.kernel.emit("ai", { type: "set_default_model", model: "chosen" });
    await flush();
    assert.equal(v.says("model:chosen"), "chosen", "a new default model is read");
  }));
