import { test } from "node:test";
import assert from "node:assert/strict";
import { channelShape, mount } from "../../../bundles/fantastic-tui-channel/src/tui_renderer.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE TERMINAL CHANNEL'S OWN VIEW (#1468): the rights it holds, by agent.

const CAN = { kernel_state: { call: ["send"] }, canvas_root: { call: ["write"] } };

const open = async (reflect) => {
  const now = { reflect };
  const kernel = fakeKernel({ replies: { reflect: () => now.reflect } });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  const d = drawn(mount, { id: "tui", agent: fakeAgent(kernel, "tui"), page, reflect: { parent_id: "kernel_state" } });
  await flush();
  return { now, kernel, page, ...d };
};

test("the rights of a channel are its lines, in their order", () => {
  assert.deepEqual(channelShape({ can: CAN }).rights.map((r) => [r.target, r.call]), [["kernel_state", ["send"]], ["canvas_root", ["write"]]]);
  assert.deepEqual(channelShape({}), { rights: [] });
});

test("the view: a row for each agent the channel may call; another line in its record shows", () =>
  withDom(async () => {
    const { now, kernel, page, body, unmount } = await open({ can: CAN });
    const p = () => body.parts;
    assert.equal(p()["view-title"].textContent, "Terminal UI");
    assert.equal(p()["section-count"].textContent, "2");
    assert.equal(p()["right:kernel_state"].textContent, "may callsend");
    now.reflect = { can: { canvas_root: { call: ["write", "send"] } } };
    kernel.emit("kernel_state", { type: "agent_updated", id: "tui" });
    await flush();
    assert.equal(p()["section-count"].textContent, "1");
    assert.equal(p()["right:kernel_state"], undefined);
    assert.equal(p()["right:canvas_root"].textContent, "may callwritesend");
    unmount();
    assert.equal(kernel.watching("tui") + kernel.watching("kernel_state") + page.listening(), 0);
  }));

test("a channel with no line, and one that is refused, each say so", () =>
  withDom(async () => {
    assert.equal((await open({})).body.parts["view-empty"].textContent, "It holds no right on another agent.");
    assert.equal((await open({ error: "no line" })).body.parts["view-refused"].textContent, "This agent could not be read.no line");
  }));
