import { test } from "node:test";
import assert from "node:assert/strict";
import { WatchHub, agentChanges, readAll, readBytes } from "../src/bundles/files/file_bridge.js";
import { FakeBridge, settle } from "./fake_bridge.js";
import { fakePage } from "./testkit.js";

test("readAll pages a long file, keeps a trailing newline and the last line's absence of one", async () => {
  const b = new FakeBridge();
  const long = Array.from({ length: 4500 }, (_, i) => `line ${i}`).join("\n");
  b.put("long.txt", long + "\n");
  b.put("nonl.txt", "a\nb");
  b.put("empty.txt", "");
  b.put("blank.txt", "\n");
  b.put("crlf.txt", "a\r\nb\r\n");
  const r = await readAll(b, "long.txt");
  assert.ok(r.ok && r.text === long + "\n");
  assert.ok(b.calls.filter((c) => c["type"] === "read").length >= 3, "paged");
  for (const [name, text] of [["nonl.txt", "a\nb"], ["empty.txt", ""], ["blank.txt", "\n"], ["crlf.txt", "a\r\nb\r\n"]]) {
    const x = await readAll(b, name);
    assert.ok(x.ok && x.text === text, name);
  }
});

test("readAll: a refusal is returned as it is; a file that changes under the read is read again, then said", async () => {
  const b = new FakeBridge();
  const nf = await readAll(b, "nope.txt");
  assert.ok(!nf.ok && nf.refusal["reason"] === "not_found");

  b.put("f.txt", Array.from({ length: 4001 }, (_, i) => `l${i}`).join("\n"));
  let reads = 0;
  const was = b.call.bind(b);
  b.call = async (p) => {
    const r = await was(p);
    if (p["type"] === "read" && ++reads % 2 === 1) b.files.set("f.txt", `${b.files.get("f.txt")}\nmore`); // changes after every first page
    return r;
  };
  const x = await readAll(b, "f.txt");
  assert.ok(!x.ok);
  assert.equal(x.refusal["reason"], "changing");
  assert.match(x.refusal.error, /kept changing/);
});

test("readBytes joins the chunks; a file over the cap is refused with its size after one call; a refusal comes back as it is", async () => {
  const b = new FakeBridge();
  b.put("doc.pdf", "%PDF-1.1 0123456789");
  b.chunk = 7;
  const r = await readBytes(b, "doc.pdf", 1024);
  assert.ok(r.ok);
  assert.equal(new TextDecoder().decode(r.bytes), "%PDF-1.1 0123456789");
  assert.deepEqual(b.calls.map((c) => [c["type"], c["path"], c["offset"]]), [["read_stream", "doc.pdf", 0], ["read_stream", "doc.pdf", 7], ["read_stream", "doc.pdf", 14]]);
  // the rest is asked for together, four at a time: nothing waits for the chunk before it (#1509)
  const held = { ...b, call: null };
  let out = 0, most = 0;
  held.call = async (p) => {
    most = Math.max(most, ++out);
    await settle();
    out--;
    return b.call(p);
  };
  b.chunk = 2;
  const long = await readBytes(held, "doc.pdf", 1024);
  assert.deepEqual([new TextDecoder().decode(long.bytes), most], ["%PDF-1.1 0123456789", 4]);
  // written while it is read: read again, whole
  let n = 0;
  held.call = async (p) => {
    if (++n === 2) b.put("doc.pdf", "%PDF-1.1 01");
    return b.call(p);
  };
  const again = await readBytes(held, "doc.pdf", 1024);
  assert.equal(new TextDecoder().decode(again.bytes), "%PDF-1.1 01");
  b.put("doc.pdf", "%PDF-1.1 0123456789");
  b.calls.length = 0;
  const big = await readBytes(b, "doc.pdf", 10);
  assert.deepEqual([big.ok, big.refusal.reason, big.refusal.size, b.calls.length], [false, "too_large", 19, 1]);
  const nf = await readBytes(b, "nope.pdf", 10);
  assert.deepEqual([nf.ok, nf.refusal.reason], [false, "not_found"]);
});

test("the hub: one watch for two holders, events reach the holders of the path or its folder, coalesced per tick", async () => {
  const b = new FakeBridge();
  b.put("src/one.txt", "1");
  const hub = new WatchHub(b, b.subscribe);
  const dir = [];
  const file = [];
  const other = [];
  await hub.hold("src", "tree", (c) => dir.push(c));
  await hub.hold("src/one.txt", "prev", (c) => file.push(c));
  await hub.hold("src", "prev", (c) => other.push(c));
  assert.equal(b.calls.filter((c) => c["type"] === "watch_path" && c["path"] === "src").length, 1, "the second holder of src did not watch again");
  b.put("src/one.txt", "2");
  b.put("src/one.txt", "3");
  b.put("src/two.txt", "x");
  await settle();
  assert.deepEqual(file.map((c) => c.path), ["src/one.txt"], "two writes in a tick are one change");
  assert.deepEqual(dir.map((c) => c.path).sort(), ["src/one.txt", "src/two.txt"]);
  assert.equal(other.length, 2);
  hub.drop("src", "tree");
  assert.ok(b.watched.has("src"), "prev still holds src");
  hub.drop("src", "prev");
  hub.dropAll("prev");
  await settle();
  assert.deepEqual([...b.watched], []);
  assert.equal(b.subscribed, false);
});

test("the hub: a refused watch is thrown to every holder waiting on it, and holds nothing", async () => {
  const b = new FakeBridge();
  const hub = new WatchHub(b, b.subscribe);
  const was = b.call.bind(b);
  b.call = async (p) => (p["type"] === "watch_path" ? { error: "watch_path: denied", reason: "denied" } : was(p));
  const a = hub.hold("src", "a", () => {});
  const c = hub.hold("src", "b", () => {});
  await assert.rejects(a, /denied/);
  await assert.rejects(c, /denied/);
  assert.deepEqual(hub.held(), []);
  assert.equal(b.calls.filter((x) => x["type"] === "unwatch_path").length, 0, "nothing was armed, so nothing is unwatched");
});

test("the hub: a hold dropped before its watch resolves sends its unwatch only after the watch resolved", async () => {
  const b = new FakeBridge();
  const hub = new WatchHub(b, b.subscribe);
  const was = b.call.bind(b);
  const order = [];
  let release = () => {};
  const gate = new Promise((r) => (release = r));
  b.call = async (p) => {
    if (p["type"] !== "watch_path") {
      order.push(String(p["type"]));
      return was(p);
    }
    await gate;
    const r = await was(p);
    order.push("watch_path");
    return r;
  };
  const held = hub.hold("src", "a", () => {});
  await settle();
  hub.drop("src", "a");
  await settle();
  assert.deepEqual(order, [], "the unwatch waits for the watch still running");
  release();
  await held;
  await settle();
  assert.deepEqual(order, ["watch_path", "unwatch_path"]);
});

test("the hub: a path held again while its unwatch waits keeps its watch", async () => {
  const b = new FakeBridge();
  const hub = new WatchHub(b, b.subscribe);
  const was = b.call.bind(b);
  const order = [];
  let release = () => {};
  const gate = new Promise((r) => (release = r));
  b.call = async (p) => {
    if (p["type"] === "watch_path") await gate;
    const r = await was(p);
    order.push(String(p["type"]));
    return r;
  };
  const first = hub.hold("src", "a", () => {});
  await settle();
  hub.drop("src", "a");
  const again = hub.hold("src", "b", () => {});
  await settle();
  release();
  await first;
  await again;
  await settle();
  assert.deepEqual(order, ["watch_path", "watch_path"], "no unwatch: the path is held again");
  assert.deepEqual(hub.held(), ["src"]);
});

// #1327: the kernel keeps its watches in memory only
test("the hub: a reconnect watches every held path again, then its holders read it again", async () => {
  const b = new FakeBridge();
  const page = fakePage();
  const hub = new WatchHub(b, b.subscribe, page.onReconnect);
  const seen = [];
  await hub.hold("src", "tree", (c) => seen.push([c.path, c.kind, b.watched.has("src")]));
  b.watched.clear(); // the kernel started again
  page.reconnect();
  await settle();
  assert.deepEqual(seen, [["src", "watched", true]]);
  hub.dropAll("tree");
  await settle();
  assert.deepEqual([[...b.watched], page.listening()], [[], 0]);
});

// #1327: the bridge holds one watch per view agent, whatever pages show it; a watcher of the agent hears its calls
test("the hub: a path another page let go is watched again while it is held here, and read again", async () => {
  const b = new FakeBridge();
  const ears = new Set();
  const agent = { on: (fn) => (ears.add(fn), () => ears.delete(fn)), call: (p) => (setImmediate(() => [...ears].forEach((fn) => fn(p))), b.call(p)) };
  const here = new WatchHub(agent, agentChanges(agent)), there = new WatchHub(agent, agentChanges(agent));
  const seen = [];
  await here.hold("src", "tree", (c) => seen.push([c.path, c.kind]));
  await there.hold("src", "tree", () => {});
  there.drop("src", "tree");
  await settle();
  assert.deepEqual([[...b.watched], seen], [["src"], [["src", "watched"]]]);
  here.drop("src", "tree");
  await settle();
  assert.deepEqual([...b.watched], [], "the last page lets go of it");
});

// a view that closes while the page's socket comes back: the watch sent again finds no agent
test("the hub: a watch sent again that finds the agent gone, or its path let go, is no error; one refused while it is held is", async () => {
  const errors = [];
  const said = console.error;
  console.error = (...a) => errors.push(a.join(" "));
  try {
    for (const meanwhile of ["gone", "gone by the answer", "let go", "held"]) {
      const b = new FakeBridge();
      const page = fakePage();
      let gone = false;
      const bridge = { call: (p) => b.call(p), gone: () => gone };
      const hub = new WatchHub(bridge, b.subscribe, page.onReconnect);
      await hub.hold("src", "tree", () => {});
      // the answer may come before the page is told that the agent was deleted
      b.call = async () => (meanwhile === "held" ? { error: "no watch", reason: "transport_error" } : { error: "no agent 'v'", reason: "unknown_agent" });
      page.reconnect();
      if (meanwhile === "gone") gone = true;
      if (meanwhile === "let go") hub.drop("src", "tree");
      await settle();
      assert.equal(errors.filter((e) => e.includes("] watch src")).length, meanwhile === "held" ? 1 : 0, meanwhile);
    }
  } finally {
    console.error = said;
  }
});
