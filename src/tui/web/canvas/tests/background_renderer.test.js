import { test } from "node:test";
import assert from "node:assert/strict";
import { BackgroundViewVM, backgroundShape, cardsOf, mount } from "../../../bundles/fantastic-background/src/background_renderer.js";
import { BackgroundVM } from "../src/bundles/backgrounds/background_vm.js";
import { BACKGROUNDS } from "../src/bundles/backgrounds/stock.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE BACKGROUND AGENT'S OWN VIEW (#1463): the backgrounds it lists by name, the one in use marked, a press picks one.

const LIST = BACKGROUNDS.map(({ name, note }) => ({ name, note }));

/** The agent `background` whose record the kernel's `update_agent` changes, as the real one does. */
function make(first = null) {
  const now = { reflect: { background: first, list: LIST }, refuse: null };
  const kernel = fakeKernel({
    replies: {
      reflect: () => now.reflect,
      update_agent: (_t, p) => {
        if (now.refuse !== null) return { error: now.refuse, reason: "not_allowed" };
        now.reflect = { ...now.reflect, background: p.background };
        kernel.emit("background", { type: "agent_updated", id: "background" });
        return { id: "background" };
      },
    },
  });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  return { now, kernel, ctx: { id: "background", agent: fakeAgent(kernel, "background"), page, reflect: { parent_id: "root" } } };
}
const pressed = (body) => Object.entries(body.parts).filter(([p, e]) => p.startsWith("pick:") && e.getAttribute("aria-pressed") === "true").map(([p]) => p.slice(5));

test("a scene in its colour sets is one card, any other background its own; every name is there once, in order", () => {
  const cards = cardsOf(LIST);
  assert.deepEqual(cards.map((c) => c.title), ["light", "isoline", "glyph", "copper", "moire", "raymarch-rings", "plasma-waves", "violet-pulse", "halftone"]);
  assert.deepEqual(cards[1].choices.map((c) => c.set), ["ember", "lagoon", "damson", "cloud"]);
  assert.deepEqual(cards.flatMap((c) => c.choices.map((k) => k.name)), LIST.map((b) => b.name));
  const apart = cardsOf([{ name: "a-x", note: "1" }, { name: "a-y", note: "2" }, { name: "b", note: "" }, { name: "c", note: "" }]);
  assert.deepEqual(apart.map((c) => c.title), ["a-x", "a-y", "b", "c"], "another note is another scene");
});

test("the shape: the pick, and the page's default when there is none", () => {
  const s = backgroundShape({ background: "copper-cloud", list: LIST });
  assert.deepEqual([s.picked, s.used, s.note, s.count], ["copper-cloud", "copper-cloud", "wire terrain · lit crests", LIST.length]);
  const none = backgroundShape({ background: null, list: LIST });
  assert.deepEqual([none.picked, none.used], ["", "light"]);
  assert.deepEqual(backgroundShape({ background: null }).cards, []);
});

test("a pick goes into the agent's record, and the view and the page's background both follow", async () => {
  const { kernel, ctx } = make();
  const page = new BackgroundVM({ kernel, id: "background" });
  await page.read();
  const vm = new BackgroundViewVM(ctx);
  await vm.start();
  await vm.pick("moire-lagoon");
  await flush();
  assert.deepEqual(kernel.sent("kernel", "update_agent"), [{ background: "moire-lagoon", type: "update_agent", id: "background" }]);
  assert.deepEqual([vm.shown.value.used, page.name.value], ["moire-lagoon", "moire-lagoon"]);
  vm.dispose();
  page.dispose();
  assert.equal(kernel.watching("background") + kernel.watching("root"), 0);
});

test("the view: names and notes, the one in use marked; a press picks; empty and refused are said", () =>
  withDom(async () => {
    const { now, kernel, ctx } = make();
    const { body, unmount } = drawn(mount, ctx);
    const again = async (reflect) => {
      now.reflect = reflect;
      kernel.emit("background", { type: "agent_updated", id: "background" });
      await flush();
    };
    await flush();
    assert.deepEqual([body.parts["view-title"].textContent, body.parts["pill:pick"].textContent, body.parts["section-count"].textContent], ["light", "Default", String(LIST.length)]);
    assert.deepEqual(Object.keys(body.parts).filter((p) => p.startsWith("pick:")).map((p) => p.slice(5)), LIST.map((b) => b.name));
    const chip = body.parts["pick:glyph-cloud"];
    assert.deepEqual([chip.textContent, chip.getAttribute("aria-label")], ["cloud", "glyph-cloud"]);
    chip.click();
    await flush();
    assert.deepEqual([pressed(body), body.parts["view-title"].textContent, body.parts["pill:pick"].textContent], [["glyph-cloud"], "glyph-cloud", "Picked"]);
    assert.equal(body.parts["pick:glyph-cloud"], chip);
    now.refuse = "no line";
    body.parts["pick:halftone"].click();
    await flush();
    assert.equal(body.parts["view-refused"].textContent, "halftone could not be picked.no line");
    await again({ background: null, list: LIST });
    assert.deepEqual([pressed(body), body.parts["view-refused"]], [["light"], undefined]);
    await again({ background: null, list: [] });
    assert.equal(body.parts["view-empty"].textContent, "This agent lists no background.");
    await again({ error: "not yours" });
    assert.equal(body.textContent, "This agent could not be read.not yours");
    unmount();
  }));
