import { test } from "node:test";
import assert from "node:assert/strict";
import { legShape, mount, readLeg } from "../../../../lib/rust/crates/bundles/fantastic-web-ws/src/leg_renderer.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE PAGE CONNECTION'S OWN VIEW (#1465): the address it mounts, what it serves, the rights it holds.

const CUT = { error: "the page's socket closed before the answer came", reason: "transport_error" };
const REFLECT = { id: "leg", parent_id: "host", can: { files: { call: ["list", "read"] }, skin: { update: ["skin"] } } };
const ROUTES = { routes: [{ kind: "websocket", path: "/{host_id}/ws" }] };

/** The leg `leg` of the host `host`, whose answers the test changes in place. */
function make() {
  const now = { reflect: REFLECT, routes: ROUTES };
  const kernel = fakeKernel({ replies: { reflect: () => now.reflect, get_routes: () => now.routes } });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  return { now, kernel, page, ctx: { id: "leg", agent: fakeAgent(kernel, "leg"), page, reflect: { parent_id: "host" } } };
}
async function open(m) {
  const d = drawn(mount, m.ctx);
  await flush();
  return d;
}
const says = (body, part) => body.parts[part]?.textContent;

test("the address, what it serves, and the rights by agent", () => {
  assert.deepEqual(legShape({ ...REFLECT, routes: ROUTES }), {
    host: "host",
    path: "/{host_id}/ws",
    any: true,
    why: "",
    rights: [
      { target: "files", call: ["list", "read"], update: [], create: [] },
      { target: "skin", call: [], update: ["skin"], create: [] },
    ],
  });
  const own = legShape({ parent_id: null, routes: { routes: [{ kind: "websocket", path: "/desk/ws" }] } });
  assert.deepEqual([own.host, own.path, own.any, own.rights], ["", "/desk/ws", false, []]);
  assert.equal(legShape({ routes: { error: "no line", hint: "ask" } }).why, "no line — ask");
  assert.equal(legShape({ routes: { routes: [] } }).why, "it names no address");
});

test("a reading is the reflect with the routes; a refused reflect is the refusal, a cut answer is cut", async () => {
  const m = make();
  assert.deepEqual(await readLeg(m.ctx.agent), { ...REFLECT, routes: ROUTES });
  m.now.routes = { error: "no line" };
  assert.deepEqual(await readLeg(m.ctx.agent), { ...REFLECT, routes: { error: "no line" } });
  m.now.routes = CUT;
  assert.deepEqual(await readLeg(m.ctx.agent), CUT);
  m.now.reflect = { error: "unknown agent" };
  assert.deepEqual(await readLeg(m.ctx.agent), { error: "unknown agent" });
});

test("the view: filled, changed by the record, read again when the socket is back", () =>
  withDom(async () => {
    const m = make();
    const { body, unmount } = await open(m);
    assert.equal(says(body, "fact:address"), "/{host_id}/ws");
    assert.equal(says(body, "fact:serves"), "The page of any agent, by its id");
    assert.equal(says(body, "fact:host"), "host");
    assert.equal(says(body, "section-count"), "2");
    assert.equal(says(body, "right:files"), "may calllistread");
    assert.equal(says(body, "right:skin"), "may setskin");

    m.now.reflect = { ...REFLECT, can: { files: { call: ["*"] } } };
    m.now.routes = { routes: [{ kind: "websocket", path: "/desk/ws" }] };
    m.kernel.emit("host", { type: "agent_updated", id: "leg", changed: ["can", "route"] });
    await flush();
    assert.equal(says(body, "fact:address"), "/desk/ws");
    assert.equal(says(body, "fact:serves"), "Pages at this address only");
    assert.equal(says(body, "section-count"), "1");
    assert.equal(says(body, "right:files"), "may calleverything");
    assert.equal(body.parts["right:skin"], undefined);

    m.now.reflect = REFLECT;
    m.page.reconnect();
    await flush();
    assert.equal(says(body, "section-count"), "2");
    unmount();
    assert.equal(body.childNodes.length, 0);
    assert.deepEqual([m.kernel.watching("leg"), m.kernel.watching("host"), m.page.listening()], [0, 0, 0]);
  }));

test("no right, an address that is not told and a refused reading each say so", () =>
  withDom(async () => {
    const m = make();
    m.now.reflect = { id: "leg", parent_id: "host" };
    m.now.routes = { error: "no line" };
    const { body } = await open(m);
    assert.equal(says(body, "view-empty"), "It holds no right on another agent.");
    assert.equal(says(body, "fact:address"), "Not known: no line");
    assert.equal(body.parts["fact:serves"], undefined);
    m.now.reflect = { error: "unknown agent" };
    m.page.reconnect();
    await flush();
    assert.equal(says(body, "view-refused"), "This agent could not be read.unknown agent");
    assert.equal(body.parts["fact:address"], undefined);
  }));
