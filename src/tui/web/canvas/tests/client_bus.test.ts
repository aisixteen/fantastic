import { test } from "node:test";
import assert from "node:assert/strict";
import { Bus, channelName } from "../src/client/bus.ts";
import type { ChannelFactory, ChannelLike } from "../src/client/bus.ts";

// THE PAGE BUS (waves §1.6): by reference in the page, a copy across the tabs of one
// canvas (BroadcastChannel per canvas), own echoes dropped, a live object kept in the page.

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

/** Live objects a structured clone refuses (an AudioNode, a MediaStream). */
class Live {}

/** Every channel of every "tab", by name; a post reaches each channel of that name —
 *  the poster's own included (a second bus in the same tab would hear it so). */
function channels(): { factory: ChannelFactory; names: string[] } {
  const all: Array<{ name: string; ch: ChannelLike }> = [];
  const names: string[] = [];
  const factory: ChannelFactory = (name) => {
    names.push(name);
    const ch: ChannelLike = {
      onmessage: null,
      postMessage(m) {
        if ((m as { data?: unknown }).data instanceof Live) throw new Error("DataCloneError: a live object cannot be cloned");
        const copy = structuredClone(m);
        for (const o of all) if (o.name === name) o.ch.onmessage?.({ data: copy });
      },
      close() {},
    };
    all.push({ name, ch });
    return ch;
  };
  return { factory, names };
}

test("in_page_delivery_is_by_reference", async () => {
  const bus = new Bus("c", { channel: () => null });
  const buf = new Float32Array([1, 2, 3]);
  const got: unknown[] = [];
  bus.scoped("mixer").on("audio", (d) => got.push(d));
  bus.scoped("kick").post("audio", buf);
  assert.equal(got.length, 0, "delivered one microtask later, not inside post");
  await flush();
  assert.equal(got[0], buf, "the same object, not a copy");
});

test("to_reaches_only_its_target", async () => {
  const bus = new Bus("c", { channel: () => null });
  const got: string[] = [];
  bus.scoped("a").on("t", () => got.push("a"));
  bus.scoped("b").on("t", () => got.push("b"));
  bus.on("t", () => got.push("page"));
  bus.scoped("x").post("t", 1, { to: "b" });
  await flush();
  assert.deepEqual(got, ["b"]);
  bus.post("t", 2);
  await flush();
  assert.deepEqual(got.slice(1).sort(), ["a", "b", "page"], "no `to`: every listener");
});

test("a_throwing_listener_is_skipped", async () => {
  const bus = new Bus("c", { channel: () => null });
  const said: unknown[] = [];
  const was = console.error;
  console.error = (...a: unknown[]) => void said.push(a);
  try {
    const got: number[] = [];
    bus.on("t", () => {
      throw new Error("boom");
    });
    bus.on("t", (d) => got.push(d as number));
    bus.post("t", 7);
    await flush();
    assert.deepEqual(got, [7], "the next listener still hears it");
    assert.equal(said.length, 1, "the throw is said");
  } finally {
    console.error = was;
  }
});

test("the_broadcast_channel_is_named_per_canvas", () => {
  const c = channels();
  new Bus("canvas_root", { channel: c.factory });
  new Bus("canvas_second", { channel: c.factory });
  assert.deepEqual(c.names, ["fantastic:canvas:canvas_root", "fantastic:canvas:canvas_second"]);
  assert.equal(channelName("x"), "fantastic:canvas:x");
});

test("own_echoes_are_dropped", async () => {
  const c = channels();
  const tab1 = new Bus("c", { channel: c.factory, nonce: "one" });
  const tab2 = new Bus("c", { channel: c.factory, nonce: "two" });
  const other = new Bus("d", { channel: c.factory, nonce: "three" });
  const got1: unknown[] = [];
  const got2: unknown[] = [];
  const gotOther: unknown[] = [];
  tab1.on("tick", (d) => got1.push(d));
  tab2.on("tick", (d) => got2.push(d));
  other.on("tick", (d) => gotOther.push(d));
  tab1.post("tick", { n: 1 });
  await flush();
  assert.deepEqual(got1, [{ n: 1 }], "once in its own tab: its echo is dropped");
  assert.deepEqual(got2, [{ n: 1 }], "the other tab of the canvas hears a copy");
  assert.deepEqual(gotOther, [], "another canvas hears nothing");
});

test("a_live_object_stays_in_page", async () => {
  const c = channels();
  const tab1 = new Bus("c", { channel: c.factory, nonce: "one" });
  const tab2 = new Bus("c", { channel: c.factory, nonce: "two" });
  const node = new Live();
  const got1: unknown[] = [];
  const got2: unknown[] = [];
  tab1.on("mixer_input", (d) => got1.push(d));
  tab2.on("mixer_input", (d) => got2.push(d));
  tab1.post("mixer_input", node);
  await flush();
  assert.equal(got1[0], node, "handed over in the page by reference");
  assert.deepEqual(got2, [], "it cannot be cloned: no other tab gets it");
});

test("a listener is told whether the message came from another tab", async () => {
  const { factory } = channels();
  const a = new Bus("c", { channel: factory, nonce: "a" });
  const b = new Bus("c", { channel: factory, nonce: "b" });
  const heardA: boolean[] = [];
  const heardB: boolean[] = [];
  a.on("t", (_d, _f, remote) => heardA.push(remote));
  b.on("t", (_d, _f, remote) => heardB.push(remote));
  a.post("t", 1);
  await flush();
  assert.deepEqual(heardA, [false]);
  assert.deepEqual(heardB, [true]);
});
