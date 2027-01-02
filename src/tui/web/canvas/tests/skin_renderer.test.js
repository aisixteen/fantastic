import { test } from "node:test";
import assert from "node:assert/strict";
import { SAMPLE, SkinViewVM, mount, sampleOf, skinShape } from "../../../bundles/fantastic-skin/src/skin_renderer.js";
import { SkinVM } from "../src/bundles/skin/skin_vm.js";
import { cssName } from "../src/bundles/skin/schema.js";
import { drawn, withDom } from "./fake_dom.js";
import { STOCK_SKINS, stockSkin } from "./skin_stock.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE SKIN AGENT'S OWN VIEW (#1462): its stock skins with their colours, the one in use marked, a press picks one.

const STOCK = STOCK_SKINS.map((s) => ({ ...s, note: `the note of ${s.name}` }));

/** The agent `skin` whose record the kernel's `update_agent` changes, as the real one does; `refuse`: why it does not. */
function make(first = null) {
  const now = { reflect: { skin: first, stock: STOCK }, refuse: null };
  const kernel = fakeKernel({
    replies: {
      reflect: () => now.reflect,
      update_agent: (_t, p) => {
        if (now.refuse !== null) return { error: now.refuse, reason: "not_allowed" };
        now.reflect = { ...now.reflect, skin: p.skin };
        kernel.emit("skin", { type: "agent_updated", id: "skin" });
        return { id: "skin" };
      },
    },
  });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  return { now, kernel, page, ctx: { id: "skin", agent: fakeAgent(kernel, "skin"), page, reflect: { parent_id: "root" } } };
}
const pressed = (body) => Object.entries(body.parts).filter(([p, e]) => p.startsWith("pick:") && e.getAttribute("aria-pressed") === "true").map(([p]) => p.slice(5));
const picks = (kernel) => kernel.sent("kernel", "update_agent");

test("the shape: the skins in the agent's order, the pick, and the backdrop's skin when there is none", () => {
  const s = skinShape({ skin: "ember", stock: STOCK }, "web");
  assert.deepEqual([s.picked, s.used, s.note, s.skins.map((k) => k.name)], ["ember", "ember", "the note of ember", ["day", "night", "dark", "glass", "ember"]]);
  const none = (backdrop) => skinShape({ skin: null, stock: STOCK }, backdrop);
  assert.deepEqual([none("web").picked, none("web").used, none("native").used], ["", "dark", "glass"]);
  assert.deepEqual(skinShape({ skin: null }, "web").skins, []);
});

test("a sample holds the skin's own values of its tokens; a skin that does not compile has none", () => {
  const day = sampleOf(stockSkin("day").tokens);
  assert.deepEqual(day.split(";").map((d) => d.slice(0, d.indexOf(":"))), SAMPLE.map(cssName));
  assert.notEqual(day, sampleOf(stockSkin("dark").tokens));
  assert.equal(sampleOf({ color: {} }), "");
});

test("a pick goes into the agent's record once, and the view and the page's skin both follow", async () => {
  const { kernel, ctx } = make();
  const page = new SkinVM({ kernel, id: "skin" });
  await page.read();
  const vm = new SkinViewVM(ctx);
  await vm.start();
  assert.deepEqual([vm.shown.value.used, page.name.value], ["dark", "dark"]);
  await vm.pick("day");
  await flush();
  assert.deepEqual(picks(kernel), [{ skin: "day", type: "update_agent", id: "skin" }]);
  assert.deepEqual([vm.shown.value.picked, vm.shown.value.used, page.name.value], ["day", "day", "day"]);
  await vm.pick("day");
  assert.equal(picks(kernel).length, 1, "the pick that is there is not written again");
  vm.dispose();
  page.dispose();
  assert.equal(kernel.watching("skin") + kernel.watching("root"), 0);
});

test("a refused pick is said and changes nothing; it is past with the next pick, or when the record picks another", async () => {
  const { now, kernel, ctx } = make("dark");
  const vm = new SkinViewVM(ctx);
  await vm.start();
  now.refuse = "no line";
  await vm.pick("day");
  assert.deepEqual([vm.failed.value, vm.shown.value.used], [{ name: "day", why: "no line" }, "dark"]);
  kernel.emit("skin", { type: "agent_updated", id: "skin" });
  await flush();
  assert.notEqual(vm.failed.value, null, "the same pick read again: still said");
  now.reflect = { ...now.reflect, skin: "ember" };
  kernel.emit("skin", { type: "agent_updated", id: "skin" });
  await flush();
  assert.deepEqual([vm.failed.value, vm.shown.value.used], [null, "ember"]);
  await vm.pick("day");
  now.refuse = null;
  await vm.pick("glass");
  assert.equal(vm.failed.value, null);
});

test("a press back to the pick that was there, while another is on its way, is written too", async () => {
  const { kernel, ctx } = make("dark");
  const vm = new SkinViewVM(ctx);
  await vm.start();
  void vm.pick("day");
  void vm.pick("dark");
  await flush();
  assert.deepEqual(picks(kernel).map((p) => p.skin), ["day", "dark"]);
  assert.equal(vm.shown.value.picked, "dark", "the last press is the one that stays");
  await vm.pick("dark");
  assert.equal(picks(kernel).length, 2);
  vm.dispose();
});

test("only the last pick's refusal is said", async () => {
  const kernel = fakeKernel({ replies: { reflect: { skin: "dark", stock: STOCK } } });
  const vm = new SkinViewVM({ id: "skin", agent: fakeAgent(kernel, "skin"), page: fakePage(), reflect: {} });
  await vm.start();
  void vm.pick("day");
  void vm.pick("ember");
  const [first, second] = kernel.held;
  second.resolve({ id: "skin" });
  first.resolve({ error: "late" });
  await flush();
  assert.equal(vm.failed.value, null);
});

test("the view: a button for each skin with its note and sample, the one in use marked; a press picks", () =>
  withDom(async () => {
    const { now, kernel, ctx } = make();
    const { body, unmount } = drawn(mount, ctx);
    await flush();
    assert.deepEqual([body.parts["view-title"].textContent, body.parts["pill:pick"].textContent, body.parts["section-count"].textContent], ["dark", "Default", "5"]);
    assert.deepEqual(pressed(body), ["dark"]);
    assert.equal(body.parts["pick:dark"].textContent, "darkIn usethe note of dark");
    assert.equal(body.parts["sample:ember"].getAttribute("style"), sampleOf(stockSkin("ember").tokens));
    const day = body.parts["pick:day"];
    day.click();
    await flush();
    assert.deepEqual([pressed(body), body.parts["view-title"].textContent, body.parts["pill:pick"].textContent], [["day"], "day", "Picked"]);
    assert.equal(body.parts["pick:day"], day, "the pressed button stays, and its focus with it");
    now.refuse = "no line";
    body.parts["pick:glass"].click();
    await flush();
    assert.equal(body.parts["view-refused"].textContent, "glass could not be picked.no line");
    assert.deepEqual(pressed(body), ["day"]);
    now.reflect = { error: "not yours" };
    kernel.emit("skin", { type: "agent_updated", id: "skin" });
    await flush();
    assert.equal(body.textContent, "This agent could not be read.not yours");
    now.reflect = { skin: null, stock: [] };
    kernel.emit("skin", { type: "agent_updated", id: "skin" });
    await flush();
    assert.equal(body.parts["view-empty"].textContent, "This agent lists no skin.");
    unmount();
  }));
